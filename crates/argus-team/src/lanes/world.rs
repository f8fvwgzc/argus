//! Git for the rule, for one branch in one repository on this computer: what [`World`] asks is
//! answered from the repository, and what has nothing to do with git by [`Outside`]. That is the
//! link, the records and the clock in the program, and a made-up network and time in the tests.

use super::mover::kind_of;
use crate::rule::{Change, CopyNow, Fetched, Forward, Id, Joined, Keeper, Refs, Whose, World};
use crate::team::complain_of;
use anyhow::{anyhow, Context, Result};
use argus_projects::bundle::{is_commit_id, lane_fetch};
use argus_projects::lane::{self, Copy, Lane, Move};
use argus_projects::ProjectInfo;
use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) trait Outside {
    fn now(&self) -> Duration;
    /// The bundle of `commit` from the computer of `from`.
    fn bring(&mut self, from: &str, commit: &str) -> Brought;
    /// Nobody works in this copy.
    fn free(&mut self, whose: Whose) -> bool;
    /// No click and no turn had this copy since the pass began to read. Else the record and
    /// the branch may be from before and after a step: a note that somebody settles and a
    /// commit without marks, or the marks and no note.
    fn quiet(&mut self, whose: Whose) -> bool;
    /// Keep everybody out of the copy until what comes back is dropped. `None`: somebody is
    /// in it.
    fn claim(&mut self, whose: Whose) -> Option<Box<dyn Any>>;
    fn settle_over(&mut self, whose: Whose) -> Result<()>;
    fn take_over(&mut self, keeper: &Keeper) -> Result<()>;
    /// Commits of this computer's user that the members have without a branch of the workspace.
    fn given(&self) -> &[String] {
        &[]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Brought {
    /// A bundle with the commit `head`: the one that was asked for, or the other computer's
    /// line that has it.
    Bundle {
        file: PathBuf,
        head: String,
    },
    Coming,
    No,
}

/// What git said once and never says otherwise. For one repository in one workspace.
#[derive(Default)]
pub(crate) struct Cache {
    /// Commits the members have too.
    shared: HashSet<String>,
    contains: HashMap<(String, String), bool>,
    dates: HashMap<String, i64>,
}

impl Cache {
    /// Nothing here may grow without an end.
    pub(crate) fn trim(&mut self) {
        if self.shared.len() + self.contains.len() + self.dates.len() > 50_000 {
            *self = Cache::default();
        }
    }

    /// Whether `older` is `newer` or in its history. Both are here.
    pub(crate) fn contains(&mut self, repository: &Path, newer: &str, older: &str) -> Result<bool> {
        if newer == older {
            return Ok(true);
        }
        let key = (newer.to_string(), older.to_string());
        if let Some(known) = self.contains.get(&key) {
            return Ok(*known);
        }
        let contains = lane::contains(repository, newer, older)?;
        self.contains.insert(key, contains);
        Ok(contains)
    }
}

/// A copy of the branch and the commit with marks it stands on while a conflict is settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folder {
    pub whose: Whose,
    pub copy: Copy,
    pub settle: Option<String>,
    /// A turn is going on there, or did not end well: also what the agent committed by itself
    /// stays here.
    pub cut: bool,
    /// The agent of a guest does not settle its conflict any more.
    pub gave_up: bool,
}

pub(crate) struct GitWorld<'a, O> {
    pub project: &'a ProjectInfo,
    pub workspace: &'a str,
    pub lane: &'a Lane,
    pub folders: Vec<Folder>,
    /// Where the branches of the copies stand, by their names.
    pub heads: BTreeMap<String, String>,
    pub cache: &'a mut Cache,
    pub outside: O,
    /// Asked for in this pass and not here.
    pub missing: HashSet<String>,
}

impl<O: Outside> GitWorld<'_, O> {
    fn open_ref(&self, member: &str, commit: &str) -> Result<String> {
        let name = self.lane.open(member, commit);
        name.ok_or_else(|| anyhow!("that is no commit of a member"))
    }

    fn folder(&self, whose: Whose) -> Result<&Folder> {
        let folder = self.folders.iter().find(|folder| folder.whose == whose);
        folder.context("there is no such copy")
    }
}

impl<O: Outside> World for GitWorld<'_, O> {
    fn now(&self) -> Duration {
        self.outside.now()
    }

    fn has(&mut self, commit: &str) -> bool {
        if self.cache.shared.contains(commit) {
            return true;
        }
        if !is_commit_id(commit) || self.missing.contains(commit) {
            return false;
        }
        let given = self.outside.given();
        let shared = lane::shared(&self.project.root, self.workspace, commit, given).unwrap_or(false);
        match shared {
            true => self.cache.shared.insert(commit.to_string()),
            false => self.missing.insert(commit.to_string()),
        };
        shared
    }

    fn contains(&mut self, newer: &str, older: &str) -> Result<bool> {
        self.cache.contains(&self.project.root, newer, older)
    }

    fn change(&mut self, changes: &[Change]) -> Result<bool> {
        let mut moves: Vec<Move> = Vec::new();
        for change in changes {
            moves.push(match change {
                Change::Line { from, to } => Move {
                    name: self.lane.line(),
                    from: from.clone(),
                    to: Some(to.clone()),
                },
                Change::Open { member, commit } => Move {
                    name: self.open_ref(member, commit)?,
                    from: None,
                    to: Some(commit.clone()),
                },
                Change::Close { member, commit } => Move {
                    name: self.open_ref(member, commit)?,
                    from: Some(commit.clone()),
                    to: None,
                },
            });
        }
        let moved = lane::move_refs(&self.project.root, &moves)?;
        for commit in moves.into_iter().filter_map(|one| one.to).filter(|_| moved) {
            self.missing.remove(&commit);
            self.cache.shared.insert(commit);
        }
        Ok(moved)
    }

    fn join(&mut self, line: &str, offered: &str) -> Result<Joined> {
        Ok(match lane::join(&self.project.root, line, offered)? {
            lane::Joined::Commit(commit) => Joined::Commit(commit),
            lane::Joined::Conflict { files } => Joined::Conflict { files },
            lane::Joined::Refused { why } => Joined::Refused { why },
        })
    }

    fn date(&mut self, commit: &str) -> i64 {
        if let Some(at) = self.cache.dates.get(commit) {
            return *at;
        }
        let dates = lane::dates(&self.project.root, &[commit.to_string()]).unwrap_or_default();
        let at = dates.get(commit).copied().unwrap_or(0);
        self.cache.dates.insert(commit.to_string(), at);
        at
    }

    fn base(&mut self) -> Result<String> {
        lane::start_point(self.project, None)
    }

    fn copies(&mut self) -> Vec<CopyNow> {
        let mut copies = Vec::new();
        for folder in &self.folders {
            // A branch that somebody deleted has nothing to offer and nowhere to go.
            if let Some(head) = self.heads.get(&folder.copy.branch) {
                copies.push(CopyNow {
                    whose: folder.whose,
                    head: head.clone(),
                    settle: folder.settle.clone(),
                    free: self.outside.free(folder.whose),
                    sends: !folder.cut && self.outside.quiet(folder.whose),
                });
            }
        }
        copies
    }

    fn settle_over(&mut self, whose: Whose) -> Result<()> {
        self.outside.settle_over(whose)?;
        for folder in self.folders.iter_mut().filter(|folder| folder.whose == whose) {
            folder.settle = None;
        }
        Ok(())
    }

    fn forward(&mut self, whose: Whose, to: &str) -> Result<Forward> {
        let Some(claimed) = self.outside.claim(whose) else {
            return Ok(Forward::InUse);
        };
        let copy = self.folder(whose)?.copy.clone();
        let went = lane::forward(self.project, &copy, to);
        drop(claimed);
        Ok(match went? {
            lane::Forward::Same | lane::Forward::Moved => {
                self.heads.insert(copy.branch, to.to_string());
                Forward::Moved
            }
            lane::Forward::Stays { why } => Forward::Stays { why },
        })
    }

    fn fetch(&mut self, from: &str, commit: &str, member: &str) -> Fetched {
        let (file, head) = match self.outside.bring(from, commit) {
            Brought::Bundle { file, head } => (file, head),
            Brought::Coming => return Fetched::Coming,
            Brought::No => return Fetched::No,
        };
        let given = self.outside.given();
        let taken = lane_fetch(&self.project.root, &file, self.lane, member, &head, given);
        // It is gone already, but for a call that did not get that far.
        let _ = std::fs::remove_file(&file);
        match taken {
            Ok(Ok(())) => {
                self.missing.remove(&head);
                self.cache.shared.insert(head.clone());
                Fetched::Got(head)
            }
            Ok(Err(why)) => Fetched::Refused(our_words(&why).to_string()),
            Err(error) => {
                complain_of("commits could not be taken in", from, kind_of(&format!("{error:#}")));
                Fetched::No
            }
        }
    }

    fn take_over(&mut self, keeper: &Keeper) -> Result<()> {
        self.outside.take_over(keeper)
    }
}

/// A reason without what git wrote behind it: that is for nobody who reads the branch.
pub(crate) fn our_words(why: &str) -> &str {
    let ends = ["\n", ": error:", ": fatal:"]
        .into_iter()
        .filter_map(|mark| why.find(mark));
    &why[..ends.min().unwrap_or(why.len())]
}

/// The refs of a branch as the rule reads them.
pub(crate) fn refs_of(refs: Option<&lane::Refs>) -> Refs {
    let Some(refs) = refs else {
        return Refs::default();
    };
    let open = refs
        .open
        .iter()
        .map(|(member, commit)| (Id::from(member), commit.clone()));
    Refs {
        line: refs.line.clone(),
        open: open.collect(),
    }
}

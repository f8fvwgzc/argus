//! A conflict that this computer has to settle: git puts both sides into a copy with its marks,
//! somebody takes the marks away, and one commit that has both sides goes to the branch.
//!
//! What stands there with marks is never offered. The way back is always open: the copy goes
//! back to where it was, and what was typed in it since stays.

use super::copies::{note_failed, At, Stand, Waits};
use super::mover::PASS;
use super::CopyRec;
use crate::host::Host;
use crate::records::Refs;
use crate::rule::{place, CopyNow, Place, Whose};
use crate::team::Inner;
use anyhow::{anyhow, bail, Result};
use argus_projects::lane::{self, Settling};
use serde_json::{json, Value};
use std::sync::Arc;

impl Inner {
    /// `…/settle {do: start}`: the user settles it. In the own copy, or in the agent's when
    /// only that one has the commit in it.
    pub(crate) fn settle_start(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At) -> Result<Value> {
        at.mover.settled(PASS);
        let mut stand = self.stand(at)?;
        if let Some((whose, rec)) = begun(&stand) {
            // The agent's turn was cut, or the program ended: the user goes on with it.
            let held = self.claim(at, whose)?;
            self.note(&**host, at, |here| {
                if let Some(copy) = here.copy_mut(whose) {
                    copy.by_agent = false;
                    copy.turn = false;
                }
            })?;
            drop(held);
            let settling = rec.settle.as_ref().ok_or_else(|| anyhow!("Nothing is being fixed."))?;
            return answer("fixing", &rec, Some(settling));
        }
        // What the agent of a guest works on is not among them.
        let for_user = |stuck: &Waits| stuck.guest.is_none_or(|guest| !stand.trying.contains(&guest));
        let mut waits = std::mem::take(&mut stand.stuck);
        waits.retain(for_user);
        if waits.is_empty() {
            bail!("No conflict in #{} waits for you.", at.name);
        }
        let root = &at.project.root;
        let mut why: Option<String> = None;
        for stuck in waits {
            let Some(line) = stand.line.clone() else {
                break;
            };
            let mut copies: Vec<CopyNow> = Vec::new();
            // Of a guest only the copy that has the commit: in every other one something of its
            // agent's would stand still.
            let mut wanted = vec![Whose::Own, Whose::Agent];
            for (whose, rec) in stand.here.copies() {
                let seen = lane::look(&at.project, &rec.copy())?;
                if seen.other_branch.is_some() {
                    continue;
                }
                if whose.guest().is_some() {
                    match lane::contains(root, &seen.head, &stuck.commit)? {
                        true => wanted.insert(0, whose),
                        false => continue,
                    }
                }
                copies.push(CopyNow {
                    whose,
                    head: seen.head,
                    settle: None,
                    free: self.movers.uses.of(&at.key(whose)).is_none(),
                    sends: true,
                });
            }
            let stuck = stuck.commit;
            let mut contains = |newer: &str, older: &str| lane::contains(root, newer, older);
            let found = place(&copies, &wanted, &stuck, &line, &mut contains)?;
            let (whose, offered) = match found {
                Some(Place::Copy(whose, offered)) => (whose, offered),
                Some(Place::New(whose)) => (whose, stuck.clone()),
                None => {
                    why = Some("Your copy has work in it that is not in the branch. Send or finish that first.".into());
                    continue;
                }
            };
            let _held = self.claim(at, whose)?;
            let (rec, _) = self.copy_at(&**host, at, whose)?;
            match self.settle_in(&**host, at, whose, &rec, &line, &offered, false)? {
                Ok(settling) => {
                    self.look_again();
                    return answer("fixing", &rec, Some(&settling));
                }
                Err(refused) => why = Some(refused),
            }
        }
        bail!("{}", why.unwrap_or_else(|| "The conflict is gone.".to_string()))
    }

    /// `…/settle {do: done}`: the marks are gone, and what stands there goes to the branch.
    pub(crate) fn settle_done(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At, chosen: &[String]) -> Result<Value> {
        let (whose, _) = begun(&self.stand(at)?).ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        let held = self.claim(at, whose)?;
        let (_, rec) = begun(&self.stand(at)?).ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        let settling = rec.settle.clone().ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        let message = format!("Merge the changes of the team into #{}", at.name);
        let settled = self.settle_out(&**host, at, whose, &rec, &settling, chosen, &message)?;
        if let Err(left) = settled {
            let mut said = answer("fixing", &rec, Some(&settling))?;
            said["marked"] = json!(left);
            return Ok(said);
        }
        drop(held);
        self.look_again();
        at.mover.settled(PASS);
        answer("done", &rec, None)
    }

    /// `…/settle {do: stop}`: back to where the copy was.
    pub(crate) fn settle_stop(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At) -> Result<Value> {
        let (whose, _) = begun(&self.stand(at)?).ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        let _held = self.claim(at, whose)?;
        let (_, rec) = begun(&self.stand(at)?).ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        let settling = rec.settle.as_ref().ok_or_else(|| anyhow!("Nothing is being fixed."))?;
        lane::settle_stop(&at.project, &rec.copy(), settling)?;
        self.note(&**host, at, |here| {
            if let Some(copy) = here.copy_mut(whose) {
                copy.settle = None;
                copy.turn = false;
            }
        })?;
        self.look_again();
        answer("stopped", &rec, None)
    }

    /// Make the commit with both sides. The inner error: files that are not done yet.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_out(
        &self,
        host: &dyn Host,
        at: &At,
        whose: Whose,
        rec: &CopyRec,
        settling: &Settling,
        chosen: &[String],
        message: &str,
    ) -> Result<Result<String, Vec<String>>> {
        // The user can settle it in the copy of an agent too, and then it is the user's work.
        let author = self.author(&at.workspace, if rec.by_agent { whose } else { Whose::Own });
        let done = lane::settle_done(&at.project, &rec.copy(), settling, chosen, message, &author)?;
        if done.is_ok() {
            // The branch of the copy stands on the new commit already. When the note cannot be
            // taken away now, the next pass sees that and does it.
            let noted = self.note(host, at, |here| {
                if whose.guest().is_none() {
                    here.tries = 0;
                    here.by_hand = false;
                }
                if let Some(copy) = here.copy_mut(whose) {
                    copy.tries = 0;
                    copy.settle = None;
                    copy.turn = false;
                    copy.by_agent = false;
                }
            });
            note_failed(noted);
        }
        Ok(done)
    }

    /// The agent gave a conflict up, or was not able to settle it twice: it is the user's now.
    /// The copy goes back when the agent had begun, so that the user can begin. One that is at
    /// another computer is for the person there, and that computer says so.
    pub(crate) fn leave_conflict(self: &Arc<Self>, host: &dyn Host, workspace: &str, lid: &str, rid: &str) {
        if self.leave_there(workspace, lid, rid) {
            return;
        }
        let mut st = self.state();
        let Some(space) = st.spaces.get_mut(workspace) else {
            return;
        };
        let known = space.repo_here(rid, lid).is_some_and(|here| here.by_hand);
        if known || space.lane_repo(rid, lid).is_none() || space.project_of(rid).is_none() {
            return;
        }
        let noted = self.change_lane(host, space, lid, |lane| {
            let here = lane.here.repos.entry(rid.to_string()).or_default();
            here.by_hand = true;
            for copy in [&mut here.own, &mut here.agent].into_iter().flatten() {
                copy.by_agent = false;
            }
        });
        if noted.is_err() {
            return note_failed(noted);
        }
        let refs = Refs {
            repo: Some(rid.to_string()),
            member: Some(space.me.hex()),
            what: Some("twice".to_string()),
            ..Refs::default()
        };
        self.lane_happened(host, space, "conflict", lid, refs);
    }
}

/// The copy in which a conflict is being settled now.
fn begun(stand: &Stand) -> Option<(Whose, CopyRec)> {
    // What the agent of a guest settles is not the user's to go on with, as long as it tries.
    let is_free = |whose: Whose, rec: &CopyRec| {
        let tries = whose.guest().is_some_and(|guest| stand.trying.contains(&guest));
        !(rec.by_agent && tries)
    };
    let mut all = stand
        .here
        .copies()
        .filter(|(whose, rec)| rec.settle.is_some() && is_free(*whose, rec));
    all.next().map(|(whose, rec)| (whose, rec.clone()))
}

fn answer(state: &str, rec: &CopyRec, settling: Option<&Settling>) -> Result<Value> {
    let marked = settling
        .map(|settling| lane::settle_left(&rec.copy(), settling))
        .transpose()?;
    Ok(json!({
        "state": state,
        "marked": marked.unwrap_or_default(),
        "choose": settling.map(|settling| settling.choose.clone()).unwrap_or_default(),
        "worktree": rec.path.display().to_string(),
    }))
}

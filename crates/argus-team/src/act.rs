//! What the user of this computer does in a workspace, each by a click in the app: the
//! link's switch, create, invite, join, admit, roles, post, drafts, share, open, leave.
//! And what the board tells and asks: run events, the TEAM block, the `note:` lines.

use crate::fence::{self, Changer, MemberLine, OverlapLine, PostLine, View};
use crate::host::{Ask, Block, Host, RunEvent};
use crate::proto::{Admitted, Msg};
use crate::records::{
    member_record, shared_record, workspace_record, DraftRec, MemberRec, PostRec, Refs, Rows, SharedRec, WorkspaceRec,
};
use crate::team::{
    clean_refs, complain, fact_text, Inner, Pending, Space, State, Team, ADMIN, DRAFTS_MAX, MEMBERS_MAX, PARTICIPANT,
    VIEWER,
};
use crate::text::{clean_line, clean_path, clean_text, random_hex, NAME_CHARS, POST_CHARS};
use crate::{config, net, repo, Fingerprint, Identity, Invite, InviteLink, JoinDecision, LinkError};
use anyhow::{anyhow, bail, Result};
use argus_projects::bundle::{is_commit_id, TEAM_REFS};
use argus_projects::ProjectInfo;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::{Duration, Instant};

/// A `started` fact of the same issue and task is not posted again inside this time.
const STARTED_AGAIN: Duration = Duration::from_secs(600);

pub(crate) fn space_mut<'a>(st: &'a mut State, workspace: &str) -> Result<&'a mut Space> {
    st.spaces
        .get_mut(workspace)
        .ok_or_else(|| anyhow!("There is no such workspace on this computer."))
}

fn link_error(error: LinkError) -> anyhow::Error {
    match error {
        LinkError::Off => anyhow!("The team link is off. Turn it on in Settings first."),
        other => anyhow!("{other}"),
    }
}

fn admin_only(space: &Space) -> Result<()> {
    if !space.is_admin() || space.rec.removed {
        bail!("Only the admin of the workspace can do this.");
    }
    Ok(())
}

/// The words of a role in a sentence.
fn a_role(role: &str) -> &'static str {
    match role {
        PARTICIPANT => "a participant",
        _ => "a viewer",
    }
}

impl Inner {
    pub(crate) fn project(host: &dyn Host, id: &str) -> Result<ProjectInfo> {
        let found = host.projects().into_iter().find(|project| project.id == id);
        let project = found.ok_or_else(|| anyhow!("There is no such project."))?;
        if !project.git {
            bail!("A workspace needs a project with a git repository.");
        }
        Ok(project)
    }

    /// `POST team`: the switch, the port, the one address and this computer's name.
    pub(crate) fn configure(&self, host: &dyn Host, body: &Value) -> Result<()> {
        let mut st = self.state();
        let mut next = st.config.clone();
        if let Some(on) = body.get("on") {
            next.on = on.as_bool().ok_or_else(|| anyhow!("`on` is true or false."))?;
        }
        if let Some(port) = body.get("port") {
            let port = port.as_u64().and_then(|port| u16::try_from(port).ok());
            let port = port.ok_or_else(|| anyhow!("The port is a number from 1024 to 65535."))?;
            config::check_port(port)?;
            next.port = port;
        }
        match body.get("address") {
            None => {}
            Some(Value::Null) => next.address = None,
            Some(Value::String(text)) => {
                let ip: IpAddr = text.trim().parse().map_err(|_| anyhow!("This is not an address."))?;
                let own = self.link.addresses().iter().any(|address| address.ip == ip);
                if !own && next.address != Some(ip) {
                    bail!("This computer has no such address on a Wi-Fi, LAN or VPN. Choose one from the list.");
                }
                next.address = Some(ip);
            }
            Some(_) => bail!("The address is a text."),
        }
        if let Some(name) = body.get("device_name") {
            let name = config::clean_device_name(name.as_str().unwrap_or_default());
            if name.is_empty() {
                bail!("Give this computer a name the others will see.");
            }
            next.device_name = name;
        }
        if next.on && next.address.is_none() {
            bail!("Choose the address of your Wi-Fi, LAN or VPN first. The link listens on that one address only.");
        }
        next.save(&self.data_dir)?;
        let renamed = next.device_name != st.config.device_name;
        let rebind = next.bind() != st.config.bind();
        st.config = next;
        if renamed {
            let name = st.config.device_name.clone();
            for space in st.spaces.values_mut().filter(|space| space.is_admin()) {
                let me = space.me;
                if let Some(rec) = space.members.get_mut(&me) {
                    rec.name = name.clone();
                }
                let stored = space
                    .members
                    .get(&me)
                    .map(|rec| member_record(space.id(), rec, host.now()));
                if let Some(Ok(record)) = stored {
                    let _ = Rows(host.store()).put(&[record]);
                }
                self.broadcast(space, &self.members_msg(space));
            }
        }
        if rebind {
            self.link.stop();
            if let Some(bind) = st.config.bind() {
                // What goes wrong is told by the link's status, and tried again later.
                let _ = self.link.start(bind);
            }
        }
        Ok(())
    }

    /// `POST team/identity/reset`: leave every workspace and become a stranger to everybody.
    pub(crate) fn reset_identity(&self, host: &dyn Host) -> Result<()> {
        let all: Vec<String> = self.state().spaces.keys().cloned().collect();
        // The certificate the others know is gone in a moment: nothing can be said later.
        self.leave(host, &all, false)?;
        let mut st = self.state();
        self.link.stop();
        let identity = Identity::reset(&self.data_dir)?;
        self.link.set_identity(identity).map_err(link_error)?;
        st.pending.clear();
        if let Some(bind) = st.config.bind() {
            let _ = self.link.start(bind);
        }
        Ok(())
    }

    /// `POST team/workspaces`: a workspace for a project, with this computer as its admin.
    pub(crate) fn create(&self, host: &dyn Host, project_id: &str, name: &str) -> Result<String> {
        let name = clean_line(name, NAME_CHARS);
        if name.is_empty() {
            bail!("Give the workspace a name.");
        }
        let project = Inner::project(host, project_id)?;
        let Some(root) = repo::root_commit(&project.root) else {
            bail!("The project's repository has no commit yet. Make a first commit, then create the workspace.");
        };
        let mut st = self.state();
        if st.spaces.values().any(|space| space.rec.project_id == project_id) {
            bail!("This project has a workspace already.");
        }
        let (me, now) = (self.me(), host.now());
        let rec = WorkspaceRec {
            id: format!("w_{}", random_hex::<8>()),
            name,
            project_id: project_id.to_string(),
            role: ADMIN.to_string(),
            admin: me.hex(),
            me: me.hex(),
            root,
            agents_read: true,
            created_at: now,
            ..WorkspaceRec::default()
        };
        let admin = MemberRec {
            id: me.hex(),
            name: st.config.device_name.clone(),
            role: ADMIN.to_string(),
            ..MemberRec::default()
        };
        Rows(host.store()).put(&[workspace_record(&rec, now)?, member_record(&rec.id, &admin, now)?])?;
        let id = rec.id.clone();
        let space = Space::new(rec, vec![admin]).ok_or_else(|| anyhow!("The workspace could not be made."))?;
        self.allow(&space);
        st.spaces.insert(id.clone(), space);
        Ok(id)
    }

    /// `POST team/workspaces/<id>`: the switch for agents (anybody) and the name (the admin).
    pub(crate) fn update(&self, host: &dyn Host, workspace: &str, body: &Value) -> Result<()> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        if let Some(read) = body.get("agents_read") {
            space.rec.agents_read = read
                .as_bool()
                .ok_or_else(|| anyhow!("`agents_read` is true or false."))?;
        }
        let name = body
            .get("name")
            .map(|name| clean_line(name.as_str().unwrap_or_default(), NAME_CHARS));
        if let Some(name) = &name {
            admin_only(space)?;
            if name.is_empty() {
                bail!("Give the workspace a name.");
            }
            space.rec.name = name.clone();
        }
        Rows(host.store()).put(&[workspace_record(&space.rec, host.now())?])?;
        if name.is_some() {
            self.broadcast(space, &self.members_msg(space));
        }
        Ok(())
    }

    /// `POST team/workspaces/<id>/invite`: the link text and the code, given out once.
    pub(crate) fn invite(&self, workspace: &str) -> Result<Invite> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        admin_only(space)?;
        if space.members.len() >= MEMBERS_MAX {
            bail!("A workspace has at most {MEMBERS_MAX} members.");
        }
        self.link.open_invite(space.id(), &space.rec.name).map_err(link_error)
    }

    pub(crate) fn close_invite(&self, workspace: &str) -> Result<()> {
        let mut st = self.state();
        admin_only(space_mut(&mut st, workspace)?)?;
        self.link.close_invite(workspace);
        Ok(())
    }

    /// `POST team/join`: ask the host of a pasted link. Returns the join's id.
    pub(crate) fn join(&self, host: &dyn Host, link: &str, code: &str, name: &str, project_id: &str) -> Result<String> {
        let link = InviteLink::parse(link).map_err(|error| anyhow!("{error}"))?;
        Inner::project(host, project_id)?;
        let mut st = self.state();
        if st.spaces.contains_key(&link.workspace_id) {
            bail!("This computer is in that workspace already.");
        }
        if st.spaces.values().any(|space| space.rec.project_id == project_id) {
            bail!("This project has a workspace already. Leave it first, or pick another project.");
        }
        let id = self.link.join(&link, code, name).map_err(link_error)?;
        let pending = Pending {
            project_id: project_id.to_string(),
            failed: None,
        };
        st.pending.insert(id.clone(), pending);
        Ok(id)
    }

    /// The host admitted this computer: check that the picked project is the workspace's,
    /// then keep the workspace and let the link connect to its members.
    pub(crate) fn joined(&self, host: &dyn Host, id: &str, data: Value) {
        let project_id = match self.state().pending.get(id) {
            Some(pending) if pending.failed.is_none() => pending.project_id.clone(),
            _ => return,
        };
        let Some(status) = self.link.joins().into_iter().find(|join| join.id == id) else {
            return;
        };
        let link = status.link;
        let host_at: Vec<SocketAddr> = link
            .addresses
            .iter()
            .map(|ip| SocketAddr::new(*ip, link.port))
            .collect();
        let taken = self.admitted(host, &project_id, &link, &host_at, data);
        let mut st = self.state();
        let space = match taken {
            Ok(space) if st.spaces.contains_key(space.id()) => {
                Err(anyhow!("This computer is in that workspace already."))
            }
            Ok(space) if st.spaces.values().any(|s| s.rec.project_id == space.rec.project_id) => {
                Err(anyhow!("This project has a workspace already."))
            }
            other => other,
        };
        let stored = space.and_then(|space| {
            let now = host.now();
            let mut records = vec![workspace_record(&space.rec, now)?];
            for member in space.members.values() {
                records.push(member_record(space.id(), member, now)?);
            }
            Rows(host.store()).put(&records)?;
            Ok(space)
        });
        match stored {
            Ok(mut space) => {
                self.allow(&space);
                // A member this computer is connected to already, through another
                // workspace, gets no new connection: it is met here.
                self.meet_connected(host, &mut space, None);
                st.spaces.insert(space.id().to_string(), space);
                st.pending.remove(id);
            }
            Err(why) => {
                if let Some(pending) = st.pending.get_mut(id) {
                    pending.failed = Some(format!("{why}"));
                }
                // The host has this computer on its list: tell it that it does not come.
                if !st.spaces.contains_key(&link.workspace_id) {
                    self.farewell(&mut st, &link.workspace_id, link.fingerprint, host_at);
                }
            }
        }
    }

    /// What the host handed over, as a workspace of `project_id`.
    fn admitted(
        &self,
        host: &dyn Host,
        project_id: &str,
        link: &InviteLink,
        host_at: &[SocketAddr],
        data: Value,
    ) -> Result<Space> {
        let unknown = || anyhow!("The host answered in a way this version of Argus does not understand.");
        let admitted: Admitted = serde_json::from_value(data).map_err(|_| unknown())?;
        if admitted.w != link.workspace_id || !is_commit_id(&admitted.root) {
            return Err(unknown());
        }
        let project = Inner::project(host, project_id)?;
        if !repo::has_commit(&project.root, &admitted.root) {
            bail!(
                "This project is not a copy of the workspace's repository: it does not have its first commit. \
                 Pick the right project and ask for another invite."
            );
        }
        let (me, lab) = (self.me(), self.link.lab());
        if admitted.members.len() > MEMBERS_MAX {
            return Err(unknown());
        }
        let mut members: Vec<MemberRec> = Vec::new();
        for entry in &admitted.members {
            let id = Fingerprint::parse(&entry.id).ok_or_else(unknown)?;
            let role_fits = match id == link.fingerprint {
                true => entry.role == ADMIN,
                false => matches!(entry.role.as_str(), PARTICIPANT | VIEWER),
            };
            if !role_fits || members.iter().any(|m| m.id == entry.id) {
                return Err(unknown());
            }
            let mut addresses: Vec<String> = Vec::new();
            let listed = entry
                .addresses
                .iter()
                .filter_map(|text| text.parse::<SocketAddr>().ok());
            let known = host_at.iter().copied().filter(|_| id == link.fingerprint);
            for address in listed.chain(known) {
                let text = address.to_string();
                if net::is_private_source(address.ip(), lab) && address.port() != 0 && !addresses.contains(&text) {
                    addresses.push(text);
                }
            }
            addresses.truncate(4);
            members.push(MemberRec {
                id: id.hex(),
                name: match clean_line(&entry.name, NAME_CHARS) {
                    name if name.is_empty() => "Member".to_string(),
                    name => name,
                },
                role: entry.role.clone(),
                addresses,
                ..MemberRec::default()
            });
        }
        let mine = members.iter().find(|m| m.id == me.hex()).ok_or_else(unknown)?;
        if !members.iter().any(|m| m.role == ADMIN) {
            return Err(unknown());
        }
        let name = match clean_line(&admitted.name, NAME_CHARS) {
            name if name.is_empty() => clean_line(&link.workspace_name, NAME_CHARS),
            name => name,
        };
        let rec = WorkspaceRec {
            id: admitted.w.clone(),
            name,
            project_id: project_id.to_string(),
            role: mine.role.clone(),
            admin: link.fingerprint.hex(),
            me: me.hex(),
            root: admitted.root.clone(),
            agents_read: true,
            created_at: host.now(),
            ..WorkspaceRec::default()
        };
        Space::new(rec, members).ok_or_else(unknown)
    }

    /// `POST team/joins/<id>`: the admin admits a waiting computer with a role, or refuses it.
    pub(crate) fn decide(&self, host: &dyn Host, join: &str, body: &Value) -> Result<()> {
        let gone =
            || anyhow!("This request is no longer there. Ask the other person to join again with another invite.");
        let request = self.link.join_requests().into_iter().find(|request| request.id == join);
        let request = request.ok_or_else(gone)?;
        let mut st = self.state();
        let space = space_mut(&mut st, &request.workspace_id)?;
        admin_only(space)?;
        let admit = body.get("admit").and_then(Value::as_bool);
        let admit = admit.ok_or_else(|| anyhow!("`admit` is true or false."))?;
        if !admit {
            self.link.decide_join(join, JoinDecision::Refuse).map_err(|_| gone())?;
            return Ok(());
        }
        // The lowest role unless the admin chose the other one. Nobody is admitted as admin.
        let role = match body.get("role").and_then(Value::as_str) {
            None | Some(VIEWER) => VIEWER,
            Some(PARTICIPANT) => PARTICIPANT,
            Some(_) => bail!("A member is admitted as viewer or participant."),
        };
        let id = request.fingerprint;
        if id == space.me {
            bail!("This is this computer itself.");
        }
        let before = space.members.get(&id).cloned();
        if before.is_none() && space.members.len() >= MEMBERS_MAX {
            bail!("A workspace has at most {MEMBERS_MAX} members.");
        }
        let name = match clean_line(&request.name, NAME_CHARS) {
            name if name.is_empty() => "Member".to_string(),
            name => name,
        };
        // Two members of one name cannot be told apart in the channel: the one that comes
        // later carries the first characters of its fingerprint behind the name.
        let same = |other: &MemberRec| other.name.to_lowercase() == name.to_lowercase();
        let name = match space.members.iter().any(|(other, rec)| *other != id && same(rec)) {
            true => {
                let short: String = name.chars().take(NAME_CHARS.saturating_sub(7)).collect();
                format!("{} {}", short.trim_end(), &id.hex()[..6])
            }
            false => name,
        };
        let member = MemberRec {
            id: id.hex(),
            name: name.clone(),
            role: role.to_string(),
            addresses: vec![SocketAddr::new(request.address, request.port).to_string()],
            ..MemberRec::default()
        };
        let rows = Rows(host.store());
        rows.put(&[member_record(space.id(), &member, host.now())?])?;
        space.members.insert(id, member);
        // First the door, then the answer: the joiner connects as soon as it hears.
        self.allow(space);
        let data = Admitted {
            w: space.id().to_string(),
            name: space.rec.name.clone(),
            root: space.rec.root.clone(),
            members: self.wire_members(space),
        };
        let data = serde_json::to_value(data)?;
        if self.link.decide_join(join, JoinDecision::Admit { data }).is_err() {
            match before {
                Some(before) => {
                    let _ = rows.put(&[member_record(space.id(), &before, host.now())?]);
                    space.members.insert(id, before);
                }
                None => {
                    let _ = rows.delete_member(space.id(), &id.hex());
                    space.members.remove(&id);
                }
            }
            self.allow(space);
            return Err(gone());
        }
        // Connected already, through another workspace: no new connection comes for it.
        self.meet_connected(host, space, Some(&[id]));
        self.broadcast(space, &self.members_msg(space));
        let text = format!("{name} joined as {}.", a_role(role));
        let _ = self.post_own(host, space, "joined", &text, "argus", None, Refs::default());
        Ok(())
    }

    /// `POST team/workspaces/<id>/members/<fp>`: another role, or off the list.
    pub(crate) fn member(&self, host: &dyn Host, workspace: &str, member: &str, body: &Value) -> Result<()> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        admin_only(space)?;
        let id = Fingerprint::parse(member).filter(|id| space.members.contains_key(id));
        let id = id.ok_or_else(|| anyhow!("There is no such member in this workspace."))?;
        if id == space.me {
            bail!("The admin's own role stays. To go, leave the workspace.");
        }
        let name = space.name_of(&id);
        if body.get("remove").and_then(Value::as_bool) == Some(true) {
            self.drop_member(host, space, &id);
            let text = format!("{name} was removed.");
            let _ = self.post_own(host, space, "left", &text, "argus", None, Refs::default());
            return Ok(());
        }
        let role = match body.get("role").and_then(Value::as_str) {
            Some(VIEWER) => VIEWER,
            Some(PARTICIPANT) => PARTICIPANT,
            _ => bail!("A member is a viewer or a participant."),
        };
        let Some(rec) = space.members.get_mut(&id) else {
            return Ok(());
        };
        rec.role = role.to_string();
        let record = member_record(workspace, rec, host.now())?;
        Rows(host.store()).put(&[record])?;
        if role == VIEWER {
            // What a viewer shared is no longer on offer, and its work is not shown.
            self.forget_shares(host, space, &id);
            if let Some(live) = space.live.get_mut(&id) {
                live.presence = None;
            }
        }
        self.broadcast(space, &self.members_msg(space));
        Ok(())
    }

    /// Say goodbye in `workspaces` and forget them. What was fetched stays in the repository.
    ///
    /// The goodbye reaches the members that are connected at this moment. With `wait`,
    /// and while the link is on, an admin that is not connected is told when it connects
    /// in the next 30 seconds; after that only the admin itself can take this computer
    /// off its list.
    pub(crate) fn leave(&self, host: &dyn Host, workspaces: &[String], wait: bool) -> Result<()> {
        let mut owed: Vec<(String, Fingerprint, Vec<SocketAddr>)> = Vec::new();
        {
            let mut st = self.state();
            let status = self.link.status();
            let connected = |member: &Fingerprint| status.peers.iter().any(|p| p.member == *member && p.connected);
            for id in workspaces {
                let Some(space) = st.spaces.remove(id) else {
                    bail!("There is no such workspace on this computer.");
                };
                if !space.rec.removed {
                    self.broadcast(&space, &Msg::Bye { w: id.clone() });
                    let admin = space.members.get(&space.admin).filter(|admin| !admin.left);
                    let apart = space.admin != space.me && !connected(&space.admin);
                    if let Some(admin) = admin.filter(|_| wait && status.listening && apart) {
                        owed.push((id.clone(), space.admin, self.dial(admin)));
                    }
                }
                self.link.close_invite(id);
                if Rows(host.store()).forget(id).is_err() {
                    complain("a workspace could not be forgotten");
                }
            }
        }
        if !workspaces.is_empty() {
            // The goodbye is on its way before the door closes.
            std::thread::sleep(Duration::from_millis(300));
        }
        let mut st = self.state();
        for id in workspaces {
            match owed.iter().find(|(workspace, ..)| workspace == id) {
                // The door stays open for the admin alone, until it is told or the time is over.
                Some((_, admin, at)) => self.farewell(&mut st, id, *admin, at.clone()),
                None => self.link.drop_workspace(id),
            }
        }
        Ok(())
    }

    /// `POST team/workspaces/<id>/channel`: what the person typed.
    pub(crate) fn say(&self, host: &dyn Host, workspace: &str, text: &str) -> Result<PostRec> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        self.post_own(host, space, "say", text, "person", None, Refs::default())
    }

    /// `POST team/workspaces/<id>/drafts/<did>`: send what an agent wrote, or drop it.
    pub(crate) fn draft(&self, host: &dyn Host, workspace: &str, draft: &str, what: &str) -> Result<()> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        let at = space.drafts.iter().position(|d| d.id == draft);
        let at = at.ok_or_else(|| anyhow!("This draft is no longer there."))?;
        match what {
            "post" => {
                let found = space.drafts[at].clone();
                let refs = Refs {
                    issue: Some(found.issue),
                    ..Refs::default()
                };
                self.post_own(host, space, "note", &found.text, "agent", found.agent.as_deref(), refs)?;
            }
            "drop" => {}
            _ => bail!("A draft is posted or dropped."),
        }
        space.drafts.remove(at);
        Rows(host.store()).delete_draft(draft)
    }

    /// `POST team/workspaces/<id>/share`: offer a committed branch, as it is now.
    pub(crate) fn share(&self, host: &dyn Host, workspace: &str, branch: &str) -> Result<SharedRec> {
        let may = |space: &Space| match space.takes_part() {
            true => Ok(()),
            false => Err(anyhow!(
                "A viewer cannot share a branch. Ask the admin for the participant role."
            )),
        };
        let project_id = {
            let mut st = self.state();
            let space = space_mut(&mut st, workspace)?;
            may(space)?;
            space.rec.project_id.clone()
        };
        let project = Inner::project(host, &project_id)?;
        let changes = argus_projects::bundle::branch_changes(&project, branch)?;
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        may(space)?;
        let me = space.me.hex();
        let old = space.shared.iter().position(|s| s.member == me && s.branch == branch);
        if old.is_none() && space.shared.iter().filter(|s| s.member == me).count() >= crate::team::SHARED_MAX {
            bail!("That is the most branches one member shares at a time. Stop sharing one first.");
        }
        let files = u32::try_from(changes.files).unwrap_or(u32::MAX);
        let shared = SharedRec {
            sid: old.map_or_else(random_hex::<8>, |at| space.shared[at].sid.clone()),
            member: me,
            branch: branch.to_string(),
            head: changes.head,
            files,
            shared_at: host.now(),
            fetched: None,
            worktree: None,
        };
        Rows(host.store()).put(&[shared_record(workspace, &shared, host.now())?])?;
        match old {
            Some(at) => space.shared[at] = shared.clone(),
            None => space.shared.push(shared.clone()),
        }
        self.broadcast(space, &Inner::shares_msg(space));
        let refs = Refs {
            branch: Some(shared.branch.clone()),
            files: Some(files),
            shared: Some(shared.id()),
            ..Refs::default()
        };
        self.fact(host, space, "shared", refs);
        Ok(shared)
    }

    /// `POST team/workspaces/<id>/shared/<sid>/unshare`: take the offer back.
    pub(crate) fn unshare(&self, host: &dyn Host, workspace: &str, shared: &str) -> Result<()> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        let found = space.shared.iter().position(|s| s.id() == shared);
        let at = found.ok_or_else(|| anyhow!("This branch is no longer shared."))?;
        if space.shared[at].member != space.me.hex() {
            bail!("Only the member who shared a branch can stop sharing it.");
        }
        Rows(host.store()).delete_shared(workspace, shared)?;
        space.shared.remove(at);
        self.broadcast(space, &Inner::shares_msg(space));
        Ok(())
    }

    /// `POST team/workspaces/<id>/shared/<sid>/open`: a worktree with the fetched branch.
    /// Returns its folder and the notice for the person.
    ///
    /// A worktree that is there from an earlier fetch is moved forward to what was
    /// fetched last, when that can be done without losing anything; else the call is
    /// refused and says at which older commit the worktree is, and why.
    pub(crate) fn open(&self, host: &dyn Host, workspace: &str, shared: &str) -> Result<(String, String)> {
        let (found, project_id, name) = {
            let mut st = self.state();
            let space = space_mut(&mut st, workspace)?;
            let found = space.shared.iter().find(|s| s.id() == shared).cloned();
            let found = found.ok_or_else(|| anyhow!("This branch is no longer shared."))?;
            let owner = Fingerprint::parse(&found.member);
            let name = owner.map(|id| space.name_of(&id)).unwrap_or_default();
            (found, space.rec.project_id.clone(), name)
        };
        let notice = format!(
            "This worktree holds the code of {name}. Running its tests, its scripts or its build runs code a teammate wrote."
        );
        let Some(fetched) = &found.fetched else {
            bail!("Fetch the branch first.");
        };
        let rest = fetched.name.strip_prefix(TEAM_REFS);
        let rest = rest.ok_or_else(|| anyhow!("The fetched branch has a name Argus did not give it."))?;
        let project = Inner::project(host, &project_id)?;
        let branch = format!("team/{rest}");
        // The worktree this offer was opened in, or the one that has the local branch from
        // an offer that was taken back and made anew.
        let kept = found.worktree.clone().filter(|path| Path::new(path).is_dir());
        let there = kept.or_else(|| repo::worktree_on(&project.root, &branch));
        let data_dir = host.data_dir();
        let path = match there {
            Some(path) => {
                let dir = Path::new(&path);
                argus_projects::checkout::forward_worktree_to_ref(&project, &fetched.name, &branch, dir, &data_dir)?;
                path
            }
            None => {
                let made =
                    argus_projects::checkout::add_worktree_from_ref(&project, &fetched.name, &branch, &data_dir)?;
                made.to_string_lossy().to_string()
            }
        };
        if found.worktree.as_ref() != Some(&path) {
            let mut st = self.state();
            if let Ok(space) = space_mut(&mut st, workspace) {
                if let Some(kept) = space.shared.iter_mut().find(|s| s.id() == shared) {
                    kept.worktree = Some(path.clone());
                    let record = shared_record(workspace, kept, host.now())?;
                    Rows(host.store()).put(&[record])?;
                }
            }
        }
        Ok((path, notice))
    }

    /// A fact of Argus itself: a run of the board, or a shared branch. Never a model's
    /// words: its sentence is made from `refs` alone, here and again on every computer
    /// that gets it ([`fact_text`]).
    fn fact(&self, host: &dyn Host, space: &mut Space, kind: &str, refs: Refs) {
        let refs = clean_refs(refs);
        if let Some(text) = fact_text(kind, &refs) {
            let _ = self.post_own(host, space, kind, &text, "argus", None, refs);
        }
    }
}

fn run_refs(run: &crate::host::Run, files: Option<usize>) -> Refs {
    Refs {
        branch: Some(run.branch.clone()).filter(|branch| !branch.is_empty()),
        issue: Some(run.issue),
        task: run.task.map(|(n, _)| n),
        of: run.task.map(|(_, of)| of),
        files: files.map(|files| u32::try_from(files).unwrap_or(u32::MAX)),
        shared: None,
        agent: None,
    }
}

impl Team {
    /// A run of the board started, finished a task or ended. Facts go to the channel by
    /// themselves (they hold numbers and a branch name, nothing a model wrote); what the
    /// agent wrote for the team becomes a draft that waits for the user's click. Nothing
    /// happens while the link is off, without a workspace for the project, or for a viewer.
    pub fn run_event(&self, host: &dyn Host, event: &RunEvent) {
        let inner = &self.inner;
        inner.load(host);
        let mut st = inner.state();
        if !st.config.on {
            return;
        }
        let run = match event {
            RunEvent::Started { run } | RunEvent::TaskDone { run, .. } | RunEvent::Ended { run, .. } => run,
        };
        let space = st
            .spaces
            .values_mut()
            .find(|space| space.rec.project_id == run.project_id);
        let Some(space) = space.filter(|space| space.takes_part()) else {
            return;
        };
        match event {
            RunEvent::Started { run } => {
                let last = space.started.get(&run.issue);
                if last.is_some_and(|(task, at)| *task == run.task && at.elapsed() < STARTED_AGAIN) {
                    return;
                }
                space.started.insert(run.issue, (run.task, Instant::now()));
                let refs = Refs {
                    agent: run.agent.map(|agent| agent.id().to_string()),
                    ..run_refs(run, None)
                };
                inner.fact(host, space, "started", refs);
            }
            RunEvent::TaskDone { run, files } => inner.fact(host, space, "done", run_refs(run, Some(*files))),
            RunEvent::Ended { run, files, ok, note } => {
                space.started.remove(&run.issue);
                // A task's end was told already. A model asked over an API changes nothing.
                if *ok && run.task.is_none() && run.agent.is_some() && *files > 0 {
                    inner.fact(host, space, "done", run_refs(run, Some(*files)));
                }
                let text = note.as_deref().map(clean_text).unwrap_or_default();
                if text.is_empty() {
                    return;
                }
                let draft = DraftRec {
                    id: format!("d_{}", random_hex::<8>()),
                    issue: run.issue,
                    agent: run.agent.map(|agent| agent.id().to_string()),
                    text: text.chars().take(POST_CHARS).collect(),
                    at: host.now(),
                };
                let rows = Rows(host.store());
                if rows.put_draft(space.id(), &draft, host.now()).is_err() {
                    complain("a draft could not be stored");
                    return;
                }
                space.drafts.push(draft);
                while space.drafts.len() > DRAFTS_MAX {
                    let oldest = space.drafts.remove(0);
                    let _ = rows.delete_draft(&oldest.id);
                }
            }
        }
    }

    /// The TEAM block for a turn the user started on the board. `None` while the link is
    /// off, without a workspace for the project, with "My agents read this workspace" off,
    /// and when there is nothing to tell (see [`fence::block`]).
    pub fn team_block(&self, host: &dyn Host, ask: &Ask) -> Option<Block> {
        let inner = &self.inner;
        inner.load(host);
        let st = inner.state();
        if !st.config.on {
            return None;
        }
        let space = st
            .spaces
            .values()
            .find(|space| space.rec.project_id == ask.project_id)?;
        if space.rec.removed || !space.rec.agents_read {
            return None;
        }
        // A number from another life of the workspace says nothing.
        let since = ask.last_seq.filter(|seq| (0..=space.rec.last_seq).contains(seq));
        let away = inner.pace.away;
        let members: Vec<MemberLine> = space
            .others()
            .map(|(id, member)| {
                let local = space.live.get(id).and_then(|live| live.presence.as_ref());
                let trees = local.map(|l| l.worktrees.as_slice()).unwrap_or_default();
                let runs = local.map(|l| l.running.as_slice()).unwrap_or_default();
                MemberLine {
                    name: member.name.clone(),
                    role: member.role.clone(),
                    state: space.state_of(id, away).to_string(),
                    worktrees: trees.iter().map(|t| (t.branch.clone(), t.changed_count)).collect(),
                    running: runs
                        .iter()
                        .map(|r| (r.issue, r.agent.id().to_string(), r.task, r.of))
                        .collect(),
                }
            })
            .collect();
        let overlaps: Vec<OverlapLine> = space
            .overlaps()
            .into_iter()
            .filter(|o| ask.branch.is_empty() || o.branch == ask.branch)
            .map(|o| OverlapLine {
                seq: o.members.iter().map(|(_, _, seq)| *seq).max().unwrap_or(0),
                path: o.path,
                worktree: o.worktree,
                members: o
                    .members
                    .iter()
                    .map(|(id, branch, _)| (space.name_of(id), branch.clone()))
                    .collect(),
            })
            .collect();
        let after = match since {
            Some(seq) => seq,
            // The first block quotes the newest posts only.
            None => {
                let far = space.index.iter().rev().nth(fence::FIRST_POSTS * 4);
                far.map_or(i64::MIN, |(seq, _)| *seq)
            }
        };
        let me = space.me.hex();
        let names: BTreeMap<String, String> = space.members.values().map(|m| (m.id.clone(), m.name.clone())).collect();
        let mut stored = Rows(host.store()).posts(space.id(), after).ok()?;
        // Posts that were missed arrive author by author: a talk is read in the order it
        // was written, by the authors' clocks, and in the order of arrival inside a second.
        stored.sort_by_key(|post| (post.at, post.seq));
        let posts: Vec<PostLine> = stored
            .into_iter()
            .filter(|post| post.author != me)
            .map(|post| PostLine {
                seq: post.seq,
                name: names.get(&post.author).cloned().unwrap_or(post.name),
                by: post.by,
                agent: post.agent,
                kind: post.kind,
                text: post.text,
            })
            .collect();
        let view = View {
            workspace: space.rec.name.clone(),
            members,
            overlaps,
            posts,
            last_seq: space.rec.last_seq,
        };
        fence::block(&view, since, &fence::fence_word())
    }

    /// The `note:` lines in front of the result of a graph tool about the file `path`
    /// (relative to the repository) of `project_id`: one for each teammate that is online
    /// and has changed that file, at most 3, sorted, no times. Empty while the link is off,
    /// without a workspace, and with "My agents read this workspace" off.
    pub fn note_lines(&self, project_id: &str, path: &str) -> Vec<String> {
        let inner = &self.inner;
        let st = inner.state();
        let Some(path) = clean_path(path).filter(|_| st.config.on) else {
            return Vec::new();
        };
        let space = st.spaces.values().find(|space| space.rec.project_id == project_id);
        let Some(space) = space.filter(|space| !space.rec.removed && space.rec.agents_read) else {
            return Vec::new();
        };
        let mut changers: Vec<Changer> = Vec::new();
        for (id, member) in space.others() {
            if member.role == VIEWER || space.state_of(id, inner.pace.away) != "online" {
                continue;
            }
            let Some(local) = space.live.get(id).and_then(|live| live.presence.as_ref()) else {
                continue;
            };
            for tree in local.worktrees.iter().filter(|tree| tree.changed_files.contains(&path)) {
                changers.push(Changer {
                    member: space.slug_of(id),
                    branch: tree.branch.clone(),
                });
            }
        }
        fence::note_lines(&path, &changers)
    }
}

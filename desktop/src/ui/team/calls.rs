//! The calls of the team link, one for each line of the contract (DESIGN.md section 15). Each
//! one blocks: run it on the background executor (`AppState::call`). With the fixture switch on
//! they are answered by `samples.rs`.
//!
//! The link and the code of an invite ([`invite`]) are for the eyes of the person who passes
//! them on: never log them and never keep them longer than the dialog that shows them.

use crate::api::team::{
    self, Channel, Done, Invite, JoinAnswer, LinkPatch, Opened, Overlaps, PostAnswer, SharedAnswer, TeamLink,
    Workspace, WorkspaceAnswer,
};
use crate::api::{ApiError, Client};
use crate::ui::projects::data::{get, post};

/// `GET team`: the link of this computer, its workspaces, who asks to join, where it asks.
pub fn link(client: &Client) -> Result<TeamLink, ApiError> {
    get(client, team::TEAM)
}

/// `POST team`: turns the link on or off, or changes its port, address or the name of this
/// computer.
pub fn set_link(client: &Client, patch: &LinkPatch) -> Result<TeamLink, ApiError> {
    post(client, team::TEAM, &patch.body())
}

/// `POST team/identity/reset`: a new fingerprint. It leaves every workspace.
pub fn reset_identity(client: &Client) -> Result<TeamLink, ApiError> {
    post(client, team::RESET_IDENTITY, &team::nothing())
}

/// `POST team/workspaces`: a workspace for a project, with this computer as its admin.
pub fn new_workspace(client: &Client, project: &str, name: &str) -> Result<Workspace, ApiError> {
    let answer: WorkspaceAnswer = post(client, team::WORKSPACES, &team::new_workspace_body(project, name))?;
    Ok(answer.workspace)
}

/// `GET team/workspaces/<id>`.
pub fn workspace(client: &Client, id: &str) -> Result<Workspace, ApiError> {
    get(client, &team::workspace_path(id))
}

/// `POST team/workspaces/<id>`: whether the agents of this computer read the channel.
pub fn set_agents_read(client: &Client, id: &str, read: bool) -> Result<Workspace, ApiError> {
    post(client, &team::workspace_path(id), &team::agents_read_body(read))
}

/// `POST team/workspaces/<id>`: another name (the admin).
pub fn rename(client: &Client, id: &str, name: &str) -> Result<Workspace, ApiError> {
    post(client, &team::workspace_path(id), &team::rename_body(name))
}

/// `POST team/workspaces/<id>/invite`: opens an invite. The only answer that has the link and
/// the code.
pub fn invite(client: &Client, id: &str) -> Result<Invite, ApiError> {
    post(client, &team::invite_path(id), &team::nothing())
}

/// `POST team/workspaces/<id>/invite/close`.
pub fn close_invite(client: &Client, id: &str) -> Result<Done, ApiError> {
    post(client, &team::close_invite_path(id), &team::nothing())
}

/// `POST team/join`: asks the computer of the link to let this one in.
pub fn join(client: &Client, link: &str, code: &str, name: &str, project: &str) -> Result<JoinAnswer, ApiError> {
    post(client, team::JOIN, &team::join_body(link, code, name, project))
}

/// `POST team/joins/<id>`: lets somebody in, as a viewer or a participant.
pub fn admit(client: &Client, join: &str, role: &str) -> Result<Done, ApiError> {
    post(client, &team::join_request_path(join), &team::admit_body(role))
}

/// `POST team/joins/<id>`: does not let them in.
pub fn refuse(client: &Client, join: &str) -> Result<Done, ApiError> {
    post(client, &team::join_request_path(join), &team::refuse_body())
}

/// `POST team/workspaces/<id>/members/<fp>`: another role for a member.
pub fn set_role(client: &Client, id: &str, member: &str, role: &str) -> Result<Workspace, ApiError> {
    post(client, &team::member_path(id, member), &team::role_body(role))
}

/// `POST team/workspaces/<id>/members/<fp>`: removes a member.
pub fn remove_member(client: &Client, id: &str, member: &str) -> Result<Workspace, ApiError> {
    post(client, &team::member_path(id, member), &team::remove_body())
}

/// `POST team/workspaces/<id>/leave`.
pub fn leave(client: &Client, id: &str) -> Result<Done, ApiError> {
    post(client, &team::leave_path(id), &team::nothing())
}

/// `GET team/workspaces/<id>/channel?after=<seq>`: the posts after one, oldest first.
pub fn channel(client: &Client, id: &str, after: i64) -> Result<Channel, ApiError> {
    get(client, &team::channel_after_path(id, after))
}

/// `POST team/workspaces/<id>/channel`: says something to the team.
pub fn say(client: &Client, id: &str, text: &str) -> Result<PostAnswer, ApiError> {
    post(client, &team::channel_path(id), &team::say_body(text))
}

/// `POST team/workspaces/<id>/drafts/<did>`: posts what an agent wants to tell the team, as it
/// is, or drops it.
pub fn draft(client: &Client, id: &str, draft: &str, post_it: bool) -> Result<Done, ApiError> {
    post(client, &team::draft_path(id, draft), &team::draft_body(post_it))
}

/// `POST team/workspaces/<id>/share`: offers a branch to the team. Only after the owner's click.
pub fn share(client: &Client, id: &str, branch: &str) -> Result<SharedAnswer, ApiError> {
    post(client, &team::share_path(id), &team::share_body(branch))
}

/// `POST team/workspaces/<id>/shared/<sid>/unshare`.
pub fn unshare(client: &Client, id: &str, shared: &str) -> Result<Done, ApiError> {
    post(client, &team::unshare_path(id, shared), &team::nothing())
}

/// `POST team/workspaces/<id>/shared/<sid>/fetch`: starts the transfer; the workspace says how
/// far it is.
pub fn fetch(client: &Client, id: &str, shared: &str) -> Result<SharedAnswer, ApiError> {
    post(client, &team::fetch_path(id, shared), &team::nothing())
}

/// `POST team/workspaces/<id>/shared/<sid>/open`: a worktree of its own for a fetched branch.
pub fn open(client: &Client, id: &str, shared: &str) -> Result<Opened, ApiError> {
    post(client, &team::open_path(id, shared), &team::nothing())
}

/// `GET team/workspaces/<id>/overlap?issue=<issue id>`: the files of an issue's worktree that a
/// teammate changed too.
pub fn overlap(client: &Client, id: &str, issue: &str) -> Result<Overlaps, ApiError> {
    get(client, &team::overlap_path(id, issue))
}

//! The calls of the team link, one for each line of the contract (DESIGN.md section 15). Each
//! one blocks: run it on the background executor (`AppState::call`). With the fixture switch on
//! they are answered by `samples.rs`. The calls about repositories, branches and agents are at
//! the end; those that change a workspace answer it as it is then
//! ([`TeamData::took_workspace`](super::data::TeamData::took_workspace) shows it at once).
//!
//! The link and the code of an invite ([`invite`]) are for the eyes of the person who passes
//! them on: never log them and never keep them longer than the dialog that shows them.

use std::collections::BTreeMap;

use super::core_cards::{Asking, asking};
use crate::api::providers::{Provider, ProvidersResponse, providers_path};
use crate::api::team::{
    self, Channel, Done, Invite, InviteTerms, JoinAnswer, JoinRequest, LinkPatch, Opened, Overlaps, PostAnswer,
    SharedAnswer, TeamLink, Workspace, WorkspaceAnswer,
};
use crate::api::workspace::{
    self, AgentPatch, BranchMade, Changes, CopyMade, Of, Sent, Settled, TurnSteps, Turns, Where, Whose,
};
use crate::api::{ApiError, Client};
use crate::ui::projects::data::{get, post, post_long};

/// The programs that can run an agent of a workspace, with their models.
pub fn programs(client: &Client) -> Result<Vec<Provider>, ApiError> {
    let all: ProvidersResponse = get(client, providers_path())?;
    Ok(all.with_here().providers)
}

/// `GET team`: the link of this computer, its workspaces, who asks to join, where it asks.
pub fn link(client: &Client) -> Result<TeamLink, ApiError> {
    get(client, team::TEAM)
}

/// Who waits for this person at other computers.
#[derive(Debug, Clone, Default)]
pub struct Waiting {
    /// Those who want into a workspace.
    pub joins: Vec<JoinRequest>,
    /// The workspaces in which agents of members ask to work on this computer.
    pub asks: Vec<Asking>,
}

/// `GET team`, and each workspace where something waits: for the menu-bar panel, which shows no
/// workspace and holds none.
pub fn waiting(client: &Client) -> Result<Waiting, ApiError> {
    let link = link(client)?;
    let waits = link
        .workspaces
        .iter()
        .filter(|row| row.needs > 0 && link.knows_guests());
    // One that does not answer leaves its members out; the panel counts them all the same.
    let theirs = waits.filter_map(|row| workspace(client, &row.id).ok());
    Ok(Waiting {
        asks: theirs.filter_map(|workspace| asking(&workspace)).collect(),
        joins: link.joins,
    })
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

/// `POST team/workspaces`: a workspace with the repositories of some projects of this computer,
/// and with this computer as its admin. `open`: whether agents of members may work here.
pub fn new_workspace(
    client: &Client,
    name: &str,
    your_name: &str,
    projects: &[String],
    open: Option<bool>,
) -> Result<Workspace, ApiError> {
    let body = team::new_workspace_body(name, your_name, projects, open);
    let answer: WorkspaceAnswer = post(client, team::WORKSPACES, &body)?;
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

/// `POST team/workspaces/<id>`: whether the members see what is changed and not committed here.
pub fn set_show_open(client: &Client, id: &str, show: bool) -> Result<Workspace, ApiError> {
    post(client, &team::workspace_path(id), &team::show_open_body(show))
}

/// `POST team/workspaces/<id>`: another name (the admin).
pub fn rename(client: &Client, id: &str, name: &str) -> Result<Workspace, ApiError> {
    post(client, &team::workspace_path(id), &team::rename_body(name))
}

/// `POST team/workspaces/<id>/invite`: opens an invite. This answer and that of [`show_invite`]
/// are the only ones that have the link and the code.
pub fn invite(client: &Client, id: &str, terms: &InviteTerms) -> Result<Invite, ApiError> {
    post(client, &team::invite_path(id), &terms.body())
}

/// `POST team/workspaces/<id>/invite`: the link and the code of the invite that is open.
pub fn show_invite(client: &Client, id: &str) -> Result<Invite, ApiError> {
    post(client, &team::invite_path(id), &team::show_invite_body())
}

/// `POST team/workspaces/<id>/invite/close`.
pub fn close_invite(client: &Client, id: &str) -> Result<Done, ApiError> {
    post(client, &team::close_invite_path(id), &team::nothing())
}

/// `POST team/join`: asks the computer of the link to let this one in.
pub fn join(client: &Client, link: &str, code: &str, name: &str) -> Result<JoinAnswer, ApiError> {
    post(client, team::JOIN, &team::join_body(link, code, name))
}

/// `POST team/joining/<id>/stop`: does not ask any longer, and forgets the request.
pub fn stop_joining(client: &Client, joining: &str) -> Result<Done, ApiError> {
    post(client, &team::stop_joining_path(joining), &team::nothing())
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

// ------------------------------------------------------------------------------------------
// Repositories
// ------------------------------------------------------------------------------------------

/// `POST .../repos`: the repository of a project of this computer comes into the workspace.
/// `open`: whether agents of members may work here.
pub fn add_repo(
    client: &Client,
    id: &str,
    project: &str,
    name: Option<&str>,
    open: Option<bool>,
) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::repos_path(id),
        &workspace::add_repo_body(project, name, open),
    )
}

/// `POST .../repos/<rid>`: a project of this computer stands for a repository of the workspace;
/// `None`: none does any more.
pub fn connect_repo(client: &Client, id: &str, repo: &str, project: Option<&str>) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::repo_path(id, repo),
        &workspace::connect_body(project),
    )
}

/// `POST .../repos/<rid>`: another name.
pub fn rename_repo(client: &Client, id: &str, repo: &str, name: &str) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::repo_path(id, repo),
        &workspace::repo_name_body(name),
    )
}

/// `POST .../repos/<rid>`: out of the workspace, for everybody.
pub fn remove_repo(client: &Client, id: &str, repo: &str) -> Result<Workspace, ApiError> {
    post(client, &workspace::repo_path(id, repo), &team::remove_body())
}

// ------------------------------------------------------------------------------------------
// Agents of members on this computer
// ------------------------------------------------------------------------------------------

/// `POST .../core`: whether agents of members may work on this computer, in this workspace. Only
/// after the owner's click: they read its code.
pub fn set_core(client: &Client, id: &str, open: bool) -> Result<Workspace, ApiError> {
    post(client, &workspace::core_path(id), &workspace::core_body(open))
}

/// The same for commands: whether these agents may run some here, such as tests.
pub fn set_core_runs(client: &Client, id: &str, runs: bool) -> Result<Workspace, ApiError> {
    post(client, &workspace::core_path(id), &workspace::core_runs_body(runs))
}

/// `POST .../core/stop`: ends what the agent of a member does here now.
pub fn stop_guest(client: &Client, id: &str, work: &str) -> Result<Workspace, ApiError> {
    post(client, &workspace::core_stop_path(id), &workspace::core_stop_body(work))
}

// ------------------------------------------------------------------------------------------
// Branches
// ------------------------------------------------------------------------------------------

/// `POST .../branches`: a branch in some of the repositories. `from`: for a repository, a branch
/// of this computer it starts from.
pub fn make_branch(
    client: &Client,
    id: &str,
    name: &str,
    repos: &[String],
    from: &BTreeMap<String, String>,
) -> Result<BranchMade, ApiError> {
    let body = workspace::new_branch_body(name, repos, from);
    post_long(client, &workspace::branches_path(id), &body)
}

/// `POST .../branches/<lid>`: more repositories.
pub fn add_to_branch(client: &Client, id: &str, branch: &str, repos: &[String]) -> Result<Workspace, ApiError> {
    let body = workspace::add_to_branch_body(repos);
    post_long(client, &workspace::branch_path(id, branch), &body)
}

/// `POST .../branches/<lid>`: closes it for everybody; the copies stay.
pub fn close_branch(client: &Client, id: &str, branch: &str) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::branch_path(id, branch),
        &workspace::close_branch_body(),
    )
}

/// `POST .../branches/<lid>`: opens a closed one again.
pub fn reopen_branch(client: &Client, id: &str, branch: &str) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::branch_path(id, branch),
        &workspace::reopen_branch_body(),
    )
}

/// `POST .../branches/<lid>/copy`: a folder of this computer to work on the branch in.
pub fn make_copy(client: &Client, id: &str, branch: &str, repo: &str) -> Result<CopyMade, ApiError> {
    let path = workspace::branch_step_path(id, branch, "copy");
    post_long(client, &path, &workspace::repo_body(repo, &Whose::Mine))
}

/// `POST .../branches/<lid>/remove_copy`: the own copy, that of the own agent, or the folder of a
/// member's agent on this computer goes. The engine refuses it while something in it is nowhere
/// else.
pub fn remove_copy(client: &Client, id: &str, branch: &str, repo: &str, whose: &Whose) -> Result<Workspace, ApiError> {
    let path = workspace::branch_step_path(id, branch, "remove_copy");
    post_long(client, &path, &workspace::repo_body(repo, whose))
}

/// `POST .../branches/<lid>/send`: what is new in the own copy, or in that of an agent, goes into
/// the branch.
pub fn send_changes(client: &Client, id: &str, branch: &str, repo: &str, whose: &Whose) -> Result<Sent, ApiError> {
    let path = workspace::branch_step_path(id, branch, "send");
    post_long(client, &path, &workspace::repo_body(repo, whose))
}

/// `POST .../branches/<lid>/undo`: gives up what the own agent left unsent in its copy. It cannot
/// be brought back: only after the person was asked.
pub fn undo_changes(client: &Client, id: &str, branch: &str, repo: &str) -> Result<Workspace, ApiError> {
    let path = workspace::branch_step_path(id, branch, "undo");
    post_long(client, &path, &workspace::repo_body(repo, &Whose::MyAgent))
}

/// `POST .../branches/<lid>/settle`: `step` is `start`, `done` or `stop`; `chosen`: files without
/// marks the person looked at.
pub fn settle(
    client: &Client,
    id: &str,
    branch: &str,
    repo: &str,
    step: &str,
    chosen: &[String],
) -> Result<Settled, ApiError> {
    let path = workspace::branch_step_path(id, branch, "settle");
    post_long(client, &path, &workspace::settle_body(repo, step, chosen))
}

/// `POST .../branches/<lid>/pull`: opens a pull request in each of `repos`. It answers at once:
/// the workspace says how far it is.
pub fn open_pulls(
    client: &Client,
    id: &str,
    branch: &str,
    repos: &[String],
    title: &str,
    text: &str,
    draft: bool,
) -> Result<Workspace, ApiError> {
    let path = workspace::branch_step_path(id, branch, "pull");
    post(client, &path, &workspace::pull_body(repos, title, text, draft))
}

/// `POST .../branches/<lid>/push`: new commits go to the pull request this computer opened.
pub fn push_branch(client: &Client, id: &str, branch: &str, repo: &str) -> Result<Workspace, ApiError> {
    let path = workspace::branch_step_path(id, branch, "push");
    post(client, &path, &workspace::repo_body(repo, &Whose::Mine))
}

/// `GET .../diff`: the changed files of a branch, of somebody's copy or of another worktree in
/// one repository; with `file` the lines of one of them; `have`: the stamp of the answer that is
/// held.
pub fn changes(
    client: &Client,
    id: &str,
    repo: &str,
    at: &Where,
    of: &Of,
    file: Option<&str>,
    have: Option<&str>,
) -> Result<Changes, ApiError> {
    get(client, &workspace::diff_path(id, repo, at, of, file, have))
}

// ------------------------------------------------------------------------------------------
// Agents
// ------------------------------------------------------------------------------------------

/// `POST .../agent`: what the agent of this computer may do for the workspace.
pub fn set_agent(client: &Client, id: &str, patch: &AgentPatch) -> Result<Workspace, ApiError> {
    post(client, &workspace::agent_path(id), &patch.body())
}

/// `POST .../agent/stop`: stops the run that goes on.
pub fn stop_agent(client: &Client, id: &str) -> Result<Workspace, ApiError> {
    post(client, &workspace::agent_stop_path(id), &team::nothing())
}

/// `POST .../agent/go`: starts the agent for a post that waits because it is old.
pub fn answer_now(client: &Client, id: &str, waiting: &str) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::agent_go_path(id),
        &workspace::answer_now_body(waiting),
    )
}

/// `POST .../agent/go`: the agent does not answer a post that waits.
pub fn drop_post(client: &Client, id: &str, waiting: &str) -> Result<Workspace, ApiError> {
    post(
        client,
        &workspace::agent_go_path(id),
        &workspace::drop_post_body(waiting),
    )
}

/// `POST .../agents`: pauses the agents of everybody, or lets them work again.
pub fn pause_agents(client: &Client, id: &str, paused: bool) -> Result<Workspace, ApiError> {
    post(client, &workspace::agents_path(id), &workspace::pause_body(paused))
}

/// `POST team/agents/stop`: stops every run for a workspace on this computer.
pub fn stop_agents(client: &Client) -> Result<Done, ApiError> {
    post(client, workspace::STOP_AGENTS, &team::nothing())
}

/// `GET .../agent/turns`: the last runs of this computer's agent.
pub fn turns(client: &Client, id: &str) -> Result<Turns, ApiError> {
    get(client, &workspace::turns_path(id))
}

/// `GET .../agent/turns/<id>`: the steps of one of them.
pub fn turn(client: &Client, id: &str, turn: &str) -> Result<TurnSteps, ApiError> {
    get(client, &workspace::turn_path(id, turn))
}

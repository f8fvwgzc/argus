//! The local API of the team: every path under `team` of the daemon's API, answered as
//! the app's contract says. A refusal is an error whose text is for the person; the
//! daemon answers it the way it answers a refused call of the board.
//!
//! Every call here is for the user of this computer: a caller on another machine is
//! refused, the reading calls too, since the answers hold what teammates wrote.

use crate::act::{space_mut, Asked};
use crate::agents::Reading;
use crate::handles::{branches_in, places_json, AGENT};
use crate::host::Host;
use crate::pair::JoinRequest;
use crate::proto::KNOWS;
use crate::records::{post_name, MemberRec, PostRec, Rows, SharedRec};
use crate::team::{Inner, LinkPlace, Space, State, Team, ADMIN, MEMBERS_MAX, PARTICIPANT, VIEWER};
use crate::text::{clean_line, rfc3339, unix_of, NAME_CHARS};
use crate::Fingerprint;
use anyhow::{anyhow, bail, Result};
use argus_projects::Call;
use serde_json::{json, Value};
use std::sync::Arc;

/// Posts one answer of the channel has unless `limit` says otherwise, and at most.
const CHANNEL_DEFAULT: usize = 200;
const CHANNEL_MAX: usize = 1_000;

fn text<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`{key}` is missing."))
}

fn time(unix: Option<i64>) -> Value {
    unix.map_or(Value::Null, |unix| json!(rfc3339(unix)))
}

impl Team {
    /// Whether `path` (what follows `/argus/api/`) is one of the team's.
    pub fn handles(path: &str) -> bool {
        path == "team" || path.starts_with("team/")
    }

    /// `"team"` of `GET status`: the switch, how many teammates are connected, how many
    /// computers wait to be let in by this computer's user, how many conflicts wait for the
    /// user, and by workspace the newest post that names the user. All of it is in memory:
    /// this is asked again and again. The daemon adds what it knows of the user's agent to
    /// `needs` and `working`.
    pub fn status(&self) -> Value {
        let (on, joins, needs, named) = {
            let st = self.inner.state();
            let needs: usize = st
                .spaces
                .values()
                .map(|space| space.lane_counts().1 + space.core_needs())
                .sum();
            let named = st.spaces.values().filter(|space| space.agents.named_seq > 0);
            let named: serde_json::Map<String, Value> = named
                .map(|space| (space.id().to_string(), json!(space.agents.named_seq)))
                .collect();
            (st.config.on, self.inner.waiting(&st).len(), needs, named)
        };
        let online = self
            .inner
            .link
            .status()
            .peers
            .iter()
            .filter(|peer| peer.connected)
            .count();
        json!({ "on": on, "online": online, "joins": joins, "needs": needs, "working": 0, "named": named })
    }

    /// Answer one call of the local API. An error is the caller's (the daemon answers 400).
    pub fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        call.only_local()?;
        self.start(host);
        let (inner, h) = (&self.inner, &**host);
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        let ok = || Ok(json!({ "ok": true }));
        match (call.method, &path[1..]) {
            ("GET", []) => Ok(inner.team_json()),
            ("POST", []) => {
                inner.configure(h, call.body)?;
                Ok(inner.team_json())
            }
            ("POST", ["identity", "reset"]) => {
                inner.reset_identity(h)?;
                Ok(inner.team_json())
            }
            ("POST", ["workspaces"]) => {
                let body = call.body;
                let ids = match body.get("project_ids").and_then(Value::as_array) {
                    Some(ids) => ids.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                    None => vec![text(body, "project_id")?.to_string()],
                };
                let your_name = body.get("your_name").and_then(Value::as_str);
                let id = inner.create(h, &ids, text(body, "name")?, your_name)?;
                if let Some(open) = body.get("open").and_then(Value::as_bool) {
                    inner.open_here(host, &id, Some(open), None)?;
                }
                Ok(json!({ "workspace": inner.workspace_json(h, &id)? }))
            }
            ("GET", ["workspaces", id]) => inner.workspace_json(h, id),
            ("POST", ["workspaces", id]) => {
                inner.update(h, id, call.body)?;
                inner.workspace_json(h, id)
            }
            ("POST", ["workspaces", id, "invite"]) => {
                let invite = inner.invite(id, call.body)?;
                Ok(json!({
                    "link": invite.link,
                    "code": invite.code,
                    "expires_at": rfc3339(unix_of(invite.expires_at)),
                    "uses": invite.uses,
                    "uses_left": invite.uses_left,
                    "used": invite.uses.saturating_sub(invite.uses_left),
                    "admit": invite.admit,
                }))
            }
            ("POST", ["workspaces", id, "invite", "close"]) => {
                inner.close_invite(id)?;
                ok()
            }
            ("POST", ["join"]) => {
                let body = call.body;
                let (link, code) = (text(body, "link")?, text(body, "code")?);
                let project_id = body.get("project_id").and_then(Value::as_str).unwrap_or_default();
                Ok(match inner.join(h, link, code, text(body, "name")?, project_id)? {
                    Asked::Host(id) => json!({ "join": { "id": id, "state": "waiting", "why": null } }),
                    // Nobody is asked, so there is no join to follow: this computer is in.
                    Asked::Member { workspace, notice } => json!({
                        "join": { "id": "", "state": "joined", "why": null },
                        "workspace": workspace,
                        "notice": notice,
                    }),
                })
            }
            ("POST", ["joins", id]) => {
                inner.decide(h, id, call.body)?;
                ok()
            }
            ("POST", ["joining", id, "stop"]) => {
                inner.stop_join(id);
                ok()
            }
            ("POST", ["workspaces", id, "members", member]) => {
                inner.member(h, id, member, call.body)?;
                inner.workspace_json(h, id)
            }
            ("POST", ["workspaces", id, "leave"]) => {
                inner.leave(h, &[id.to_string()], true)?;
                ok()
            }
            ("GET", ["workspaces", id, "channel"]) => {
                let after = call.param("after").and_then(|after| after.parse::<i64>().ok());
                let limit = call.param("limit").and_then(|limit| limit.parse::<usize>().ok());
                inner.channel_json(h, id, after, limit.unwrap_or(CHANNEL_DEFAULT).clamp(1, CHANNEL_MAX))
            }
            ("POST", ["workspaces", id, "channel"]) => {
                let post = inner.say(h, id, text(call.body, "text")?)?;
                let st = inner.state();
                let space = st
                    .spaces
                    .get(*id)
                    .ok_or_else(|| anyhow!("There is no such workspace on this computer."))?;
                Ok(json!({ "post": post_json(space, &post, &space.reading()) }))
            }
            ("POST", ["workspaces", id, "drafts", draft]) => {
                inner.draft(h, id, draft, text(call.body, "do")?)?;
                ok()
            }
            ("POST", ["workspaces", id, "share"]) => {
                let shared = inner.share(h, id, text(call.body, "branch")?)?;
                inner.shared_answer(id, &shared.id())
            }
            ("POST", ["workspaces", id, "shared", shared, "unshare"]) => {
                inner.unshare(h, id, shared)?;
                ok()
            }
            ("POST", ["workspaces", id, "shared", shared, "fetch"]) => {
                inner.fetch(host, id, shared)?;
                inner.shared_answer(id, shared)
            }
            ("POST", ["workspaces", id, "shared", shared, "open"]) => {
                let (worktree, notice) = inner.open(h, id, shared)?;
                Ok(json!({ "worktree": worktree, "notice": notice }))
            }
            ("GET", ["workspaces", id, "overlap"]) => {
                let issue = call.param("issue").filter(|issue| !issue.is_empty());
                let connected = space_mut(&mut inner.state(), id)?.connected();
                // The branches of the issue's worktrees: only their files count then. The board
                // is asked without the lock.
                let branches: Vec<(String, String)> = match issue {
                    None => Vec::new(),
                    Some(issue) => {
                        let of =
                            |(rid, project): &(String, String)| Some((rid.clone(), h.issue_branch(project, &issue)?));
                        connected.iter().filter_map(of).collect()
                    }
                };
                let mut st = inner.state();
                let space = space_mut(&mut st, id)?;
                Ok(json!({ "overlaps": overlaps_json(space, &branches) }))
            }
            ("POST", ["workspaces", id, "agents"]) => {
                inner.pause_all(h, id, call.body)?;
                inner.workspace_json(h, id)
            }
            ("GET", ["workspaces", id, "diff"]) => {
                space_mut(&mut inner.state(), id)?;
                inner.diff_call(host, id, call).unwrap_or_else(no_call)
            }
            (_, ["workspaces", id, "repos", rest @ ..]) => {
                space_mut(&mut inner.state(), id)?;
                inner.repo_call(host, id, rest, call).unwrap_or_else(no_call)
            }
            (_, ["workspaces", id, "core", rest @ ..]) => {
                space_mut(&mut inner.state(), id)?;
                inner.core_call(host, id, rest, call).unwrap_or_else(no_call)
            }
            (_, ["workspaces", id, "branches", rest @ ..]) => {
                space_mut(&mut inner.state(), id)?;
                inner.branch_call(host, id, rest, call).unwrap_or_else(no_call)
            }
            _ => no_call(),
        }
    }
}

fn no_call() -> Result<Value> {
    bail!("There is no such call of the team API.")
}

fn role_rank(role: &str) -> u8 {
    match role {
        ADMIN => 0,
        PARTICIPANT => 1,
        VIEWER => 2,
        _ => 3,
    }
}

/// The overlaps, with `branches` (repository and branch) only those of these branches here.
fn overlaps_json(space: &Space, branches: &[(String, String)]) -> Value {
    let all = space.overlaps();
    let is_one = |o: &crate::overlap::Overlap| {
        branches
            .iter()
            .any(|(rid, branch)| (&o.repo, &o.branch) == (rid, branch))
    };
    let shown = all.iter().filter(|o| branches.is_empty() || is_one(o));
    let list: Vec<Value> = shown
        .map(|o| {
            let members: Vec<Value> = o
                .members
                .iter()
                .map(|(id, branch, _)| json!({ "id": id.hex(), "name": space.name_of(id), "branch": branch }))
                .collect();
            json!({ "path": o.path, "worktree": o.worktree, "members": members, "repo": o.repo })
        })
        .collect();
    json!(list)
}

fn post_json(space: &Space, post: &PostRec, names: &Reading) -> Value {
    let author = Fingerprint::parse(&post.author);
    let name = author
        .filter(|id| space.members.contains_key(id))
        .map(|id| space.name_of(&id));
    let id = post_name(&post.author, post.n);
    let of_argus = post.by == "argus";
    let (mentions, branches) = places_json(
        &space.mentions(post, &names.members),
        &branches_in(&post.text, &names.lanes),
    );
    json!({
        "seq": post.seq,
        "chain": if of_argus { 0 } else { space.agents.chain(&id) },
        "id": id,
        "mentions": mentions,
        "branches": branches,
        "at": rfc3339(post.at),
        "kind": post.kind,
        "text": post.text,
        "author": {
            "member": post.author,
            "name": name.unwrap_or_else(|| post.name.clone()),
            "kind": post.by,
            "agent": post.agent,
            "me": post.author == space.rec.me,
        },
        "refs": post.refs,
    })
}

/// What a member says of its own agent, `Null` when it says nothing.
fn agent_json(space: &Space, id: &Fingerprint, state: &str, handle: &str) -> Value {
    let Some(told) = space.agent_of(id) else {
        return Value::Null;
    };
    let away = state != "online";
    let now = |value: Value| if away { Value::Null } else { value };
    json!({
        "handle": format!("{handle}{AGENT}"),
        "by": told.by,
        "level": told.level,
        "state": if away && told.state != "off" { "away" } else { &told.state },
        "branch": now(json!(told.lid)),
        "since": now(time(told.since)),
        "until": now(time(told.until)),
        "why": now(json!(told.why)),
    })
}

fn member_json(space: &Space, id: &Fingerprint, member: &MemberRec, state: &str, seen: Value, handle: &str) -> Value {
    let me = *id == space.me;
    let (mut worktrees, mut running) = (Vec::new(), Vec::new());
    for repo in space.repos_now() {
        let rid = &repo.told.rid;
        let local = match me {
            true => space.own_in(rid),
            false => space.theirs_in(id, rid),
        };
        let Some(local) = local else {
            continue;
        };
        worktrees.extend(local.worktrees.iter().map(|tree| {
            json!({
                "name": tree.name,
                "branch": tree.branch,
                "head": tree.head,
                "dirty": tree.dirty,
                "changed_files": tree.changed_files,
                "changed_count": tree.changed_count,
                "repo": rid,
                "open": tree.open,
            })
        }));
        running.extend(
            local.running.iter().map(
                |run| json!({ "issue": run.issue, "agent": run.agent, "task": run.task, "of": run.of, "repo": rid }),
            ),
        );
    }
    json!({
        "id": member.id,
        "name": member.name,
        "role": member.role,
        "me": me,
        "state": state,
        "last_seen": seen,
        "handle": handle,
        // One that was never here since this version knows the word is taken for one like this.
        "version": if me || member.version == 0 { KNOWS } else { member.version.min(KNOWS) },
        "takes_part": member.role != VIEWER,
        "agent": agent_json(space, id, state, handle),
        "worktrees": worktrees,
        "running": running,
        "left": member.left,
    })
}

fn shared_json(space: &Space, shared: &SharedRec) -> Value {
    let id = shared.id();
    let mine = shared.member == space.rec.me;
    let owner = Fingerprint::parse(&shared.member);
    let transfer = space
        .transfers
        .get(&id)
        .map(|t| json!({ "state": t.state, "bytes": t.bytes, "why": t.why }));
    let fetched = shared
        .fetched
        .as_ref()
        .map(|f| json!({ "ref": f.name, "head": f.head, "at": rfc3339(f.at) }));
    let worktree = shared
        .worktree
        .as_ref()
        .filter(|path| std::path::Path::new(path).is_dir());
    // The owner's branch has moved on since the click: what is shared is still the old commit.
    let own = space
        .own
        .worktrees
        .iter()
        .find(|tree| mine && tree.branch == shared.branch);
    let stale = own.is_some_and(|tree| !tree.head.is_empty() && tree.head != shared.head);
    json!({
        "id": id,
        "member": shared.member,
        "member_name": owner.map(|id| space.name_of(&id)).unwrap_or_default(),
        "mine": mine,
        "branch": shared.branch,
        "head": shared.head,
        "files": shared.files,
        "shared_at": rfc3339(shared.shared_at),
        "fetched": fetched,
        "transfer": transfer,
        "worktree": worktree,
        "stale": stale,
    })
}

impl Inner {
    /// The computers that wait for a click of this computer's user, oldest first. One whose
    /// invite says its role already is let in without a click and is not among them.
    fn waiting(&self, st: &State) -> Vec<JoinRequest> {
        let mut requests = self.link.join_requests();
        requests.retain(|request| {
            let space = st.spaces.get(&request.workspace_id);
            request.admit.is_none() && space.is_some_and(Space::is_admin)
        });
        requests
    }

    /// `GET team`.
    pub(crate) fn team_json(&self) -> Value {
        let st = self.state();
        let status = self.link.status();
        // A socket on an address this computer no longer has hears nobody: that is not
        // listening, and the page says why.
        let place = self.link_place(&st.config);
        let listening = status.listening && matches!(place, LinkPlace::Here);
        let was = st.config.address.map(|ip| ip.to_string());
        let (error, moved) = match (&place, &was) {
            (LinkPlace::Gone(now), Some(was)) => (
                Some(format!(
                    "This computer no longer has the address {was}. The link listens again when the address is back. \
                     On another network, choose that network's address."
                )),
                // Only a person says yes to a network. Without any there is nothing to choose.
                (!now.is_empty()).then(|| json!({ "was": was, "now": now })),
            ),
            _ => (status.error.clone(), None),
        };
        let away = self.pace.away;
        let waiting = self.waiting(&st);
        let workspaces: Vec<Value> = st
            .spaces
            .values()
            .map(|space| {
                let online = space
                    .others()
                    .filter(|(id, _)| space.state_of(id, away) == "online")
                    .count();
                let (branches, conflicts) = space.lane_counts();
                json!({
                    "id": space.id(),
                    "name": space.rec.name,
                    "project_id": space.rec.project_id,
                    "role": space.rec.role,
                    "repos": self.repos_short_json(space),
                    "branches": branches,
                    "conflicts": conflicts,
                    "joins": waiting.iter().filter(|request| request.workspace_id == space.id()).count(),
                    "named_seq": space.agents.named_seq,
                    // The daemon adds what it knows of the user's agent, here and in `agent`.
                    "needs": conflicts + space.core_needs(),
                    "agent": null,
                    "free": MEMBERS_MAX.saturating_sub(space.members.len()),
                    "members": space.members.values().filter(|m| !m.left).count(),
                    // This computer counts while its link is on.
                    "online": online + usize::from(listening && !space.rec.removed),
                    "last_seq": space.rec.last_seq,
                    "removed": space.rec.removed,
                    "closed": space.rec.closed,
                })
            })
            .collect();
        let name_of = |workspace: &str| st.spaces.get(workspace).map(|s| s.rec.name.clone()).unwrap_or_default();
        let joins: Vec<Value> = waiting
            .iter()
            .map(|request| {
                json!({
                    "id": request.id,
                    "workspace": request.workspace_id,
                    "workspace_name": name_of(&request.workspace_id),
                    "name": clean_line(&request.name, NAME_CHARS),
                    "fingerprint": request.fingerprint.hex(),
                    "address": request.address.to_string(),
                    "asked_at": rfc3339(unix_of(request.asked_at)),
                })
            })
            .collect();
        let joining: Vec<Value> = self
            .link
            .joins()
            .iter()
            .map(|join| {
                let failed = st.pending.get(&join.id).and_then(|pending| pending.failed.clone());
                let (state, why) = match (&join.state, failed) {
                    (_, Some(why)) => ("failed", Some(why)),
                    (crate::JoinState::Failed { why }, None) => ("failed", Some(why.clone())),
                    (state, None) => (state.word(), None),
                };
                let address = join.link.addresses.first();
                let at = address.map(|ip| std::net::SocketAddr::new(*ip, join.link.port).to_string());
                json!({
                    "id": join.id,
                    "workspace_name": join.link.workspace_name,
                    "project_id": st.pending.get(&join.id).map(|pending| pending.project_id.clone()),
                    "host": at.unwrap_or_default(),
                    // Until the host answered it is looked for; after that its admin is waited for.
                    "reached": join.reached,
                    "state": state,
                    "why": why,
                    // Why the host does not answer, while the join waits for it.
                    "hint": join.hint,
                    "can_stop": state == "waiting",
                })
            })
            .collect();
        json!({
            "on": st.config.on,
            "port": st.config.port,
            "address": st.config.address.map(|ip| ip.to_string()),
            "addresses": self.link.addresses(),
            "device_name": st.config.device_name,
            "suggested_name": self.suggested_name(&st),
            "fingerprint": status.fingerprint.hex(),
            "listening": listening,
            "error": error,
            "moved": moved,
            "warnings": self.firewall.warning().filter(|_| listening).into_iter().collect::<Vec<&str>>(),
            "knocked": status.knocked.map(
                |knocked| json!({ "address": knocked.address.to_string(), "at": rfc3339(unix_of(knocked.at)) })
            ),
            "workspaces": workspaces,
            "joins": joins,
            "joining": joining,
        })
    }

    /// The name to offer this computer's user: the one of another workspace, else the one git
    /// knows, else the one of the account, else this computer's.
    fn suggested_name(&self, st: &State) -> String {
        let mut spaces: Vec<&Space> = st
            .spaces
            .values()
            .filter(|space| !space.rec.my_name.is_empty())
            .collect();
        spaces.sort_by_key(|space| std::cmp::Reverse(space.rec.created_at));
        let typed = spaces.first().map(|space| space.rec.my_name.clone());
        let account = || std::env::var("USER").ok().filter(|name| !name.is_empty());
        let name = typed.or_else(|| self.known().person.clone()).or_else(account);
        let name = clean_line(&name.unwrap_or_default(), NAME_CHARS);
        match name.is_empty() {
            true => st.config.device_name.clone(),
            false => name,
        }
    }

    /// `GET team/workspaces/<id>`.
    pub(crate) fn workspace_json(&self, host: &dyn Host, workspace: &str) -> Result<Value> {
        let st = self.state();
        let space = st.spaces.get(workspace);
        let space = space.ok_or_else(|| anyhow!("There is no such workspace on this computer."))?;
        let (now, away) = (host.now(), self.pace.away);
        let invite = match space.is_admin() {
            true => self.link.invite(workspace),
            false => None,
        };
        let mut members: Vec<(&Fingerprint, &crate::records::MemberRec)> = space.members.iter().collect();
        members.sort_by_key(|(id, m)| (role_rank(&m.role), m.name.to_lowercase(), **id));
        let handles = space.handles();
        let members: Vec<Value> = members
            .into_iter()
            .map(|(id, member)| {
                let state = match *id == space.me {
                    true => "online",
                    false => space.state_of(id, away),
                };
                let last_seen = match state {
                    "online" => Some(now),
                    _ => member.last_seen,
                };
                let handle = handles.get(id).map_or("", String::as_str);
                member_json(space, id, member, state, time(last_seen), handle)
            })
            .collect();
        let rules = &space.agents.rules;
        let paused_by = Fingerprint::parse(&rules.by)
            .map(|id| space.name_of(&id))
            .unwrap_or_default();
        let paused = rules
            .paused
            .then(|| json!({ "by": rules.by, "name": paused_by, "at": rfc3339(rules.at) }));
        let known = self.known();
        let mut shared: Vec<&SharedRec> = space.shared.iter().collect();
        shared.sort_by_key(|s| (std::cmp::Reverse(s.shared_at), s.id()));
        let shared: Vec<Value> = shared.into_iter().map(|s| shared_json(space, s)).collect();
        let drafts: Vec<Value> = space
            .drafts
            .iter()
            .map(|d| json!({ "id": d.id, "issue": d.issue, "agent": d.agent, "text": d.text, "at": rfc3339(d.at) }))
            .collect();
        Ok(json!({
            "id": space.id(),
            "name": space.rec.name,
            "project_id": space.rec.project_id,
            "role": space.rec.role,
            "admin": space.rec.admin,
            "me": space.rec.me,
            "agents_read": space.rec.agents_read,
            "invite": invite.map(|invite| json!({
                "open": true,
                "expires_at": rfc3339(unix_of(invite.expires_at)),
                "uses": invite.uses,
                "uses_left": invite.uses_left,
                "used": invite.uses.saturating_sub(invite.uses_left),
                "admit": invite.admit,
            })),
            "agents_paused": paused,
            "show_open": space.rec.show_open,
            "repos": self.repos_json(&st, space, &known),
            "branches": self.branches_json(space, &known),
            "core": self.core_json(space),
            // The daemon puts it in: it knows the user's agent.
            "agent": null,
            "members": members,
            "shared": shared,
            "overlaps": overlaps_json(space, &[]),
            "drafts": drafts,
            "last_seq": space.rec.last_seq,
            "removed": space.rec.removed,
            "closed": space.rec.closed,
            "lost": self.lost_json(space),
        }))
    }

    /// `{"shared": …}` for one shared branch.
    fn shared_answer(&self, workspace: &str, shared: &str) -> Result<Value> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        let found = space.shared.iter().find(|s| s.id() == shared);
        let found = found.ok_or_else(|| anyhow!("This branch is no longer shared."))?;
        Ok(json!({ "shared": shared_json(space, found) }))
    }

    /// `GET team/workspaces/<id>/channel`: with `after`, the first `limit` posts behind
    /// that sequence number; without it, the newest `limit`. Oldest first either way.
    fn channel_json(&self, host: &dyn Host, workspace: &str, after: Option<i64>, limit: usize) -> Result<Value> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        let from = match after {
            Some(after) => after,
            None => {
                let first = space.index.len().checked_sub(limit).and_then(|at| space.index.get(at));
                first.map_or(i64::MIN, |(seq, _)| seq - 1)
            }
        };
        let posts = Rows(host.store()).posts(workspace, from)?;
        let names = space.reading();
        let posts = posts.iter().take(limit);
        let posts: Vec<Value> = posts.map(|post| post_json(space, post, &names)).collect();
        Ok(json!({ "posts": posts, "last_seq": space.rec.last_seq }))
    }
}

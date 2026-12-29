//! The local API of the team: every path under `team` of the daemon's API, answered as
//! the app's contract says. A refusal is an error whose text is for the person; the
//! daemon answers it the way it answers a refused call of the board.
//!
//! Every call here is for the user of this computer: a caller on another machine is
//! refused, the reading calls too, since the answers hold what teammates wrote.

use crate::act::space_mut;
use crate::host::Host;
use crate::records::{PostRec, Rows, SharedRec};
use crate::team::{Inner, Space, Team, ADMIN, PARTICIPANT, VIEWER};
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

    /// `"team"` of `GET status`: the switch, and how many teammates are connected.
    pub fn status(&self) -> Value {
        let on = self.inner.state().config.on;
        let online = self
            .inner
            .link
            .status()
            .peers
            .iter()
            .filter(|peer| peer.connected)
            .count();
        json!({ "on": on, "online": online })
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
                let id = inner.create(h, text(call.body, "project_id")?, text(call.body, "name")?)?;
                Ok(json!({ "workspace": inner.workspace_json(h, &id)? }))
            }
            ("GET", ["workspaces", id]) => inner.workspace_json(h, id),
            ("POST", ["workspaces", id]) => {
                inner.update(h, id, call.body)?;
                inner.workspace_json(h, id)
            }
            ("POST", ["workspaces", id, "invite"]) => {
                let invite = inner.invite(id)?;
                Ok(json!({
                    "link": invite.link,
                    "code": invite.code,
                    "expires_at": rfc3339(unix_of(invite.expires_at)),
                }))
            }
            ("POST", ["workspaces", id, "invite", "close"]) => {
                inner.close_invite(id)?;
                ok()
            }
            ("POST", ["join"]) => {
                let body = call.body;
                let (link, code) = (text(body, "link")?, text(body, "code")?);
                let id = inner.join(h, link, code, text(body, "name")?, text(body, "project_id")?)?;
                Ok(json!({ "join": { "id": id, "state": "waiting", "why": null } }))
            }
            ("POST", ["joins", id]) => {
                inner.decide(h, id, call.body)?;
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
                Ok(json!({ "post": post_json(space, &post) }))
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
                let mut st = inner.state();
                let space = space_mut(&mut st, id)?;
                // The branch of the issue's worktree: only its files count then.
                let branch = issue.and_then(|issue| h.issue_branch(&space.rec.project_id, &issue));
                Ok(json!({ "overlaps": overlaps_json(space, branch.as_deref()) }))
            }
            _ => bail!("There is no such call of the team API."),
        }
    }
}

fn role_rank(role: &str) -> u8 {
    match role {
        ADMIN => 0,
        PARTICIPANT => 1,
        VIEWER => 2,
        _ => 3,
    }
}

fn overlaps_json(space: &Space, branch: Option<&str>) -> Value {
    let all = space.overlaps();
    let shown = all.iter().filter(|o| branch.is_none_or(|branch| o.branch == branch));
    let list: Vec<Value> = shown
        .map(|o| {
            let members: Vec<Value> = o
                .members
                .iter()
                .map(|(id, branch, _)| json!({ "id": id.hex(), "name": space.name_of(id), "branch": branch }))
                .collect();
            json!({ "path": o.path, "worktree": o.worktree, "members": members })
        })
        .collect();
    json!(list)
}

fn post_json(space: &Space, post: &PostRec) -> Value {
    let author = Fingerprint::parse(&post.author);
    let name = author
        .filter(|id| space.members.contains_key(id))
        .map(|id| space.name_of(&id));
    json!({
        "seq": post.seq,
        "id": format!("p_{}_{}", &post.author[..post.author.len().min(12)], post.n),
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
    /// `GET team`.
    pub(crate) fn team_json(&self) -> Value {
        let st = self.state();
        let status = self.link.status();
        // A socket on an address this computer no longer has hears nobody: that is not
        // listening, and the page says why.
        let gone = st.config.address.filter(|_| self.address_gone(&st.config));
        let listening = status.listening && gone.is_none();
        let error = match gone {
            Some(ip) => Some(format!(
                "This computer no longer has the address {ip}. The link listens again when the address is back. \
                 On another network, choose that network's address."
            )),
            None => status.error.clone(),
        };
        let away = self.pace.away;
        let workspaces: Vec<Value> = st
            .spaces
            .values()
            .map(|space| {
                let online = space
                    .others()
                    .filter(|(id, _)| space.state_of(id, away) == "online")
                    .count();
                json!({
                    "id": space.id(),
                    "name": space.rec.name,
                    "project_id": space.rec.project_id,
                    "role": space.rec.role,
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
        let joins: Vec<Value> = self
            .link
            .join_requests()
            .iter()
            .filter(|request| st.spaces.get(&request.workspace_id).is_some_and(Space::is_admin))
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
                    "state": state,
                    "why": why,
                })
            })
            .collect();
        json!({
            "on": st.config.on,
            "port": st.config.port,
            "address": st.config.address.map(|ip| ip.to_string()),
            "addresses": self.link.addresses(),
            "device_name": st.config.device_name,
            "fingerprint": status.fingerprint.hex(),
            "listening": listening,
            "error": error,
            "workspaces": workspaces,
            "joins": joins,
            "joining": joining,
        })
    }

    /// `GET team/workspaces/<id>`.
    pub(crate) fn workspace_json(&self, host: &dyn Host, workspace: &str) -> Result<Value> {
        let mut st = self.state();
        let space = space_mut(&mut st, workspace)?;
        let (now, away) = (host.now(), self.pace.away);
        let invite = match space.is_admin() {
            true => self.link.invite(workspace),
            false => None,
        };
        let mut members: Vec<(&Fingerprint, &crate::records::MemberRec)> = space.members.iter().collect();
        members.sort_by_key(|(id, m)| (role_rank(&m.role), m.name.to_lowercase(), **id));
        let members: Vec<Value> = members
            .into_iter()
            .map(|(id, member)| {
                let me = *id == space.me;
                let state = match me {
                    true => "online",
                    false => space.state_of(id, away),
                };
                let local = match me {
                    true => Some(&space.own),
                    false => space.live.get(id).and_then(|live| live.presence.as_ref()),
                };
                let last_seen = match state {
                    "online" => Some(now),
                    _ => member.last_seen,
                };
                json!({
                    "id": member.id,
                    "name": member.name,
                    "role": member.role,
                    "me": me,
                    "state": state,
                    "last_seen": time(last_seen),
                    "worktrees": local.map(|l| json!(l.worktrees)).unwrap_or_else(|| json!([])),
                    "running": local.map(|l| json!(l.running)).unwrap_or_else(|| json!([])),
                    "left": member.left,
                })
            })
            .collect();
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
            "invite": invite.map(|until| json!({ "open": true, "expires_at": rfc3339(unix_of(until)) })),
            "members": members,
            "shared": shared,
            "overlaps": overlaps_json(space, None),
            "drafts": drafts,
            "last_seq": space.rec.last_seq,
            "removed": space.rec.removed,
            "closed": space.rec.closed,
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
        let posts: Vec<Value> = posts.iter().take(limit).map(|post| post_json(space, post)).collect();
        Ok(json!({ "posts": posts, "last_seq": space.rec.last_seq }))
    }
}

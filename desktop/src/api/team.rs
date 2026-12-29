//! Wire types, paths and bodies of the team link (DESIGN.md section 15), tolerant like
//! [`super::models`]: a key the engine does not send takes its default, a key this version does
//! not know is left alone, and a kind or a state it does not know is plain text that the views
//! draw quietly.
//!
//! A **workspace** belongs to one project and is shared by the computers of one network. The
//! engine holds the link; the app only asks the engine on this computer (`team/...` under the
//! API prefix) and never speaks to another computer itself.
//!
//! Times are RFC 3339 texts ([`unix_of`] reads one). A member is known by the fingerprint of its
//! device: 64 hex characters. Names, branch names and the texts of posts come from other
//! computers: never log them, and never draw them as markdown.

use serde_json::{Value, json};

use super::client::encode_component;
use super::models::wire;

/// A member who invites, admits and removes. One for each workspace.
pub const ADMIN: &str = "admin";
/// A member who posts, shares and fetches.
pub const PARTICIPANT: &str = "participant";
/// A member who reads the channel and sees who is there.
pub const VIEWER: &str = "viewer";

/// The states of a member.
pub mod presence {
    pub const ONLINE: &str = "online";
    pub const AWAY: &str = "away";
    /// Admitted, and never seen on the link since.
    pub const NEVER: &str = "never";
    /// The member left the workspace. The engine says it with `left` of the member, not with
    /// its state: [`super::Workspace::presence_of`] gives this word.
    pub const LEFT: &str = "left";
}

/// Who a post is by.
pub mod author {
    pub const PERSON: &str = "person";
    pub const AGENT: &str = "agent";
    /// A fact Argus wrote down itself: no words of a model.
    pub const ARGUS: &str = "argus";
}

/// The kinds of a post.
pub mod post {
    /// What a person wrote.
    pub const SAY: &str = "say";
    /// What an agent wanted the team to know, posted by its user.
    pub const NOTE: &str = "note";
    pub const STARTED: &str = "started";
    pub const DONE: &str = "done";
    pub const SHARED: &str = "shared";
    pub const JOINED: &str = "joined";
    pub const LEFT: &str = "left";
}

/// The states of a transfer and of a request to join.
pub mod state {
    pub const FETCHING: &str = "fetching";
    pub const FAILED: &str = "failed";
    pub const WAITING: &str = "waiting";
    pub const JOINED: &str = "joined";
    pub const REFUSED: &str = "refused";
}

wire! {
    /// `GET team`, and the answer of `POST team` and of `POST team/identity/reset`.
    pub struct TeamLink {
        /// The switch. Off: no port is open and no workspace is live.
        pub on: bool,
        pub port: i64,
        /// The one address the link is bound to; none chosen yet.
        pub address: Option<String>,
        /// The addresses of this computer the link could be bound to.
        pub addresses: Vec<Address>,
        pub device_name: String,
        /// This device: 64 hex characters.
        pub fingerprint: String,
        /// The port is open right now.
        pub listening: bool,
        /// Why the link does not work, in the engine's words.
        pub error: Option<String>,
        pub workspaces: Vec<WorkspaceRow>,
        /// Who asks to join a workspace of which this computer is the admin.
        pub joins: Vec<JoinRequest>,
        /// What this computer asked to join.
        pub joining: Vec<Joining>,
    }

    /// An address of this computer.
    pub struct Address {
        pub ip: String,
        /// The interface, like `en0`.
        pub name: String,
        /// `"lan" | "vpn" | "loopback"`.
        pub kind: String,
    }

    /// A workspace in the list of `GET team`.
    pub struct WorkspaceRow {
        pub id: String,
        pub name: String,
        /// The project of THIS computer it belongs to.
        pub project_id: String,
        /// The role of this computer in it.
        pub role: String,
        pub members: i64,
        pub online: i64,
        /// The number of the newest post that is here.
        pub last_seq: i64,
        /// The admin removed this computer: the workspace is still listed until it is left.
        pub removed: bool,
        /// The admin left: nobody can be admitted or removed any more. An engine that says
        /// this only in the workspace itself leaves it out here.
        pub closed: bool,
    }

    /// Someone who asks to join, on the admin's computer.
    pub struct JoinRequest {
        pub id: String,
        pub workspace: String,
        pub workspace_name: String,
        /// The name the other side typed: it proves nothing.
        pub name: String,
        pub fingerprint: String,
        pub address: String,
        pub asked_at: String,
    }

    /// A request of this computer to join a workspace.
    pub struct Joining {
        pub id: String,
        pub workspace_name: String,
        /// `"192.168.1.20:8788"`.
        pub host: String,
        /// `"waiting" | "joined" | "refused" | "failed"`.
        pub state: String,
        pub why: Option<String>,
        /// The project of this computer the request was sent for, when the engine says it.
        pub project_id: Option<String>,
    }

    /// `GET team/workspaces/<id>`.
    pub struct Workspace {
        pub id: String,
        pub name: String,
        pub project_id: String,
        /// The role of this computer.
        pub role: String,
        /// The admin's fingerprint.
        pub admin: String,
        /// This computer's fingerprint.
        pub me: String,
        /// The agents of this computer get what the team says and does.
        pub agents_read: bool,
        /// The invitation that is open; its link and code are never in an answer to a GET.
        pub invite: Option<InviteState>,
        pub members: Vec<Member>,
        pub shared: Vec<Shared>,
        pub overlaps: Vec<Overlap>,
        /// What an agent of this computer wants to tell the team. Nothing of it is posted
        /// before the user says so.
        pub drafts: Vec<Draft>,
        pub last_seq: i64,
        /// The admin removed this computer from the workspace: nothing of it arrives any more.
        pub removed: bool,
        /// The admin left the workspace: its members stay, and nobody can be admitted or
        /// removed any more.
        pub closed: bool,
    }

    /// `workspace.invite`.
    pub struct InviteState {
        pub open: bool,
        pub expires_at: String,
    }

    /// A member of a workspace with what its computer tells about itself.
    pub struct Member {
        /// The fingerprint.
        pub id: String,
        pub name: String,
        /// `"admin" | "participant" | "viewer"`.
        pub role: String,
        pub me: bool,
        /// `"online" | "away" | "never"`.
        pub state: String,
        pub last_seen: Option<String>,
        pub worktrees: Vec<MemberWorktree>,
        pub running: Vec<Running>,
        /// The member left the workspace and is still on its list.
        pub left: bool,
    }

    /// A worktree of the project on a member's computer. No absolute path, no title.
    pub struct MemberWorktree {
        /// The name of its folder.
        pub name: String,
        pub branch: String,
        pub head: String,
        pub dirty: bool,
        /// At most 200 names, relative to the repository.
        pub changed_files: Vec<String>,
        pub changed_count: i64,
    }

    /// A run on a member's computer.
    pub struct Running {
        /// The number of the issue on that member's board.
        pub issue: i64,
        /// `"codex" | "claude"`.
        pub agent: String,
        /// The task that is worked on, counted from 1, of `of`; 0 of 0 without a list.
        pub task: i64,
        pub of: i64,
    }

    /// A branch a member shared: it can be fetched from that member's computer.
    pub struct Shared {
        pub id: String,
        pub member: String,
        pub member_name: String,
        pub mine: bool,
        pub branch: String,
        pub head: String,
        /// Files changed against the default branch.
        pub files: i64,
        pub shared_at: String,
        /// It is here: in a ref of this computer's repository.
        pub fetched: Option<Fetched>,
        /// It is on its way, or did not arrive.
        pub transfer: Option<Transfer>,
        /// The worktree it was opened in: an absolute path on this computer.
        pub worktree: Option<String>,
    }

    /// `shared.fetched`.
    pub struct Fetched {
        #[serde(rename = "ref")]
        pub name: String,
        pub head: String,
        pub at: String,
    }

    /// `shared.transfer`.
    pub struct Transfer {
        /// `"fetching" | "failed"`.
        pub state: String,
        pub bytes: i64,
        pub why: Option<String>,
    }

    /// A file this computer changed that a teammate changed too. A warning, nothing more.
    pub struct Overlap {
        pub path: String,
        /// The worktree of this computer the file is changed in.
        pub worktree: String,
        pub members: Vec<OverlapMember>,
    }

    /// `overlap.members[]`.
    pub struct OverlapMember {
        pub id: String,
        pub name: String,
        pub branch: String,
    }

    /// Answer of `GET team/workspaces/<id>/overlap?issue=<issue id>`.
    pub struct Overlaps {
        pub overlaps: Vec<Overlap>,
    }

    /// What an agent wants to tell the team, until the user posts or drops it.
    pub struct Draft {
        pub id: String,
        pub issue: i64,
        pub agent: String,
        /// A model's words about the user's work: never log them.
        pub text: String,
        pub at: String,
    }

    /// `GET team/workspaces/<id>/channel?after=<seq>&limit=<n>`.
    pub struct Channel {
        pub posts: Vec<Post>,
        pub last_seq: i64,
    }

    /// A post of the channel. `text` is a teammate's: never log it.
    pub struct Post {
        /// Its number on this computer: it only grows.
        pub seq: i64,
        pub id: String,
        pub at: String,
        /// `"say" | "note" | "started" | "done" | "shared" | "joined" | "left"`.
        pub kind: String,
        pub text: String,
        pub author: Author,
        pub refs: Refs,
    }

    /// Who a post is by.
    pub struct Author {
        /// The fingerprint of the member whose computer wrote it.
        pub member: String,
        pub name: String,
        /// `"person" | "agent" | "argus"`.
        pub kind: String,
        /// `"codex" | "claude"`, of an agent.
        pub agent: Option<String>,
        /// It is of this computer.
        pub me: bool,
    }

    /// The few things a post points at.
    pub struct Refs {
        pub branch: Option<String>,
        pub issue: Option<i64>,
        pub task: Option<i64>,
        pub of: Option<i64>,
        pub files: Option<i64>,
        /// The id of a shared branch.
        pub shared: Option<String>,
    }

    /// Answer of `POST team/workspaces` and of what changes a workspace.
    pub struct WorkspaceAnswer {
        pub workspace: Workspace,
    }

    /// Answer of `POST team/workspaces/<id>/invite`. The link and the code are shown once, by
    /// the dialog that asked: never keep, log or save them.
    pub struct Invite {
        pub link: String,
        pub code: String,
        pub expires_at: String,
    }

    /// Answer of `POST team/join`.
    pub struct JoinAnswer {
        pub join: JoinState,
    }

    /// `join` of [`JoinAnswer`].
    pub struct JoinState {
        pub id: String,
        pub state: String,
        pub why: Option<String>,
    }

    /// Answer of `POST team/workspaces/<id>/channel`.
    pub struct PostAnswer {
        pub post: Post,
    }

    /// Answer of `POST .../share` and of `POST .../shared/<sid>/fetch`.
    pub struct SharedAnswer {
        pub shared: Shared,
    }

    /// Answer of `POST .../shared/<sid>/open`.
    pub struct Opened {
        pub worktree: String,
        /// What the user should know before running anything in it.
        pub notice: String,
    }

    /// `{"ok": true}`.
    pub struct Done {
        pub ok: bool,
    }

    /// `status.team`: the link in two numbers, for the places that do not ask for more.
    pub struct TeamStatus {
        pub on: bool,
        pub online: i64,
    }
}

impl TeamLink {
    /// The workspace of a project of this computer.
    pub fn workspace_of(&self, project: &str) -> Option<&WorkspaceRow> {
        self.workspaces.iter().find(|w| w.project_id == project)
    }
}

impl Workspace {
    /// This computer may post, share and fetch: not a viewer, and not removed by the admin.
    pub fn takes_part(&self) -> bool {
        !self.removed && (self.role == ADMIN || self.role == PARTICIPANT)
    }

    pub fn is_admin(&self) -> bool {
        self.role == ADMIN
    }

    /// The state of a member as the app shows it, from what the engine says and from the link
    /// of this computer (`listening`). This computer is online only while its link listens and
    /// the admin did not remove it: with the link off no teammate sees it. A member who left
    /// is [`presence::LEFT`].
    pub fn presence_of<'a>(&self, member: &'a Member, listening: bool) -> &'a str {
        match (member.left, member.me) {
            (true, _) => presence::LEFT,
            (false, true) if member.state == presence::ONLINE && (!listening || self.removed) => presence::AWAY,
            _ => member.state.as_str(),
        }
    }

    /// The members that are there now, counted in one way for the panel and for the row of the
    /// sidebar: see [`Workspace::presence_of`].
    pub fn online(&self, listening: bool) -> usize {
        let here = |member: &&Member| self.presence_of(member, listening) == presence::ONLINE;
        self.members.iter().filter(here).count()
    }
}

impl Shared {
    /// It is on its way here.
    pub fn is_fetching(&self) -> bool {
        self.transfer.as_ref().is_some_and(|t| t.state == state::FETCHING)
    }
}

/// `GET team`, `POST team`.
pub const TEAM: &str = "team";
/// `POST team/identity/reset`: a new device key; this computer leaves every workspace.
pub const RESET_IDENTITY: &str = "team/identity/reset";
/// `POST team/workspaces`.
pub const WORKSPACES: &str = "team/workspaces";
/// `POST team/join`.
pub const JOIN: &str = "team/join";

/// `team/workspaces/<id>`: `GET` reads it, `POST` changes `agents_read` or its name.
pub fn workspace_path(id: &str) -> String {
    format!("team/workspaces/{}", encode_component(id))
}

/// `POST team/workspaces/<id>/invite`.
pub fn invite_path(id: &str) -> String {
    format!("{}/invite", workspace_path(id))
}

/// `POST team/workspaces/<id>/invite/close`.
pub fn close_invite_path(id: &str) -> String {
    format!("{}/invite/close", workspace_path(id))
}

/// `POST team/joins/<id>`: admit or refuse.
pub fn join_request_path(id: &str) -> String {
    format!("team/joins/{}", encode_component(id))
}

/// `POST team/workspaces/<id>/members/<fingerprint>`: another role, or out.
pub fn member_path(id: &str, member: &str) -> String {
    format!("{}/members/{}", workspace_path(id), encode_component(member))
}

/// `POST team/workspaces/<id>/leave`.
pub fn leave_path(id: &str) -> String {
    format!("{}/leave", workspace_path(id))
}

/// `team/workspaces/<id>/channel`: `POST` says something.
pub fn channel_path(id: &str) -> String {
    format!("{}/channel", workspace_path(id))
}

/// How many posts one answer of the channel has at most.
pub const CHANNEL_LIMIT: usize = 200;

/// `GET team/workspaces/<id>/channel?after=<seq>&limit=<n>`: the posts after `after`.
pub fn channel_after_path(id: &str, after: i64) -> String {
    format!("{}?after={after}&limit={CHANNEL_LIMIT}", channel_path(id))
}

/// `POST team/workspaces/<id>/drafts/<draft>`.
pub fn draft_path(id: &str, draft: &str) -> String {
    format!("{}/drafts/{}", workspace_path(id), encode_component(draft))
}

/// `POST team/workspaces/<id>/share`.
pub fn share_path(id: &str) -> String {
    format!("{}/share", workspace_path(id))
}

fn shared_path(id: &str, shared: &str, step: &str) -> String {
    format!("{}/shared/{}/{step}", workspace_path(id), encode_component(shared))
}

/// `POST team/workspaces/<id>/shared/<sid>/unshare`.
pub fn unshare_path(id: &str, shared: &str) -> String {
    shared_path(id, shared, "unshare")
}

/// `POST team/workspaces/<id>/shared/<sid>/fetch`: starts; the workspace says how it goes.
pub fn fetch_path(id: &str, shared: &str) -> String {
    shared_path(id, shared, "fetch")
}

/// `POST team/workspaces/<id>/shared/<sid>/open`.
pub fn open_path(id: &str, shared: &str) -> String {
    shared_path(id, shared, "open")
}

/// `GET team/workspaces/<id>/overlap?issue=<issue id>`.
pub fn overlap_path(id: &str, issue: &str) -> String {
    format!("{}/overlap?issue={}", workspace_path(id), encode_component(issue))
}

/// Body of `POST team`: only what is named changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LinkPatch {
    pub on: Option<bool>,
    pub port: Option<u16>,
    pub address: Option<String>,
    pub device_name: Option<String>,
}

impl LinkPatch {
    /// The switch alone.
    pub fn switch(on: bool) -> Self {
        Self {
            on: Some(on),
            ..Default::default()
        }
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::Map::new();
        if let Some(on) = self.on {
            body.insert("on".into(), on.into());
        }
        if let Some(port) = self.port {
            body.insert("port".into(), port.into());
        }
        if let Some(address) = &self.address {
            body.insert("address".into(), address.as_str().into());
        }
        if let Some(name) = &self.device_name {
            body.insert("device_name".into(), name.as_str().into());
        }
        Value::Object(body)
    }
}

/// Body of a `POST` that says nothing more than its path.
pub fn nothing() -> Value {
    json!({})
}

/// Body of `POST team/workspaces`.
pub fn new_workspace_body(project: &str, name: &str) -> Value {
    json!({ "project_id": project, "name": name })
}

/// Body of `POST team/workspaces/<id>`: whether the agents of this computer read the workspace.
pub fn agents_read_body(read: bool) -> Value {
    json!({ "agents_read": read })
}

/// Body of `POST team/workspaces/<id>`: another name (the admin).
pub fn rename_body(name: &str) -> Value {
    json!({ "name": name })
}

/// Body of `POST team/join`. The code is typed by the user and goes nowhere else.
pub fn join_body(link: &str, code: &str, name: &str, project: &str) -> Value {
    json!({ "link": link, "code": code, "name": name, "project_id": project })
}

/// Body of `POST team/joins/<id>` that admits. Nobody is admitted as an admin: a role that is
/// not the participant's is the viewer's.
pub fn admit_body(role: &str) -> Value {
    json!({ "admit": true, "role": given_role(role) })
}

/// Body of `POST team/joins/<id>` that refuses.
pub fn refuse_body() -> Value {
    json!({ "admit": false })
}

/// Body of `POST team/workspaces/<id>/members/<fingerprint>`: another role.
pub fn role_body(role: &str) -> Value {
    json!({ "role": given_role(role) })
}

/// Body of `POST team/workspaces/<id>/members/<fingerprint>`: out of the workspace.
pub fn remove_body() -> Value {
    json!({ "remove": true })
}

/// The roles a member can be given: the viewer's, unless the participant's is named.
fn given_role(role: &str) -> &'static str {
    if role == PARTICIPANT { PARTICIPANT } else { VIEWER }
}

/// Body of `POST team/workspaces/<id>/channel`.
pub fn say_body(text: &str) -> Value {
    json!({ "text": text })
}

/// Body of `POST team/workspaces/<id>/drafts/<draft>`: post it as it is, or drop it.
pub fn draft_body(post: bool) -> Value {
    json!({ "do": if post { "post" } else { "drop" } })
}

/// Body of `POST team/workspaces/<id>/share`.
pub fn share_body(branch: &str) -> Value {
    json!({ "branch": branch })
}

/// The seconds since 1970 of an RFC 3339 time (`2026-12-29T10:42:07Z`, with or without a
/// fraction, with `Z` or an offset like `+08:00`). `None` for anything else: such a time is
/// not shown.
pub fn unix_of(time: &str) -> Option<i64> {
    let bytes = time.as_bytes();
    let number = |from: usize, to: usize| -> Option<i64> {
        let digits = bytes.get(from..to)?;
        digits.iter().all(u8::is_ascii_digit).then_some(())?;
        std::str::from_utf8(digits).ok()?.parse().ok()
    };
    let is = |at: usize, wanted: &[u8]| bytes.get(at).is_some_and(|b| wanted.contains(b));
    if !(is(4, b"-") && is(7, b"-") && is(10, b"Tt ") && is(13, b":") && is(16, b":")) {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut at = 19;
    if is(at, b".") {
        at += 1;
        let digits = bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        at += digits;
    }
    let offset = match bytes.get(at)? {
        b'Z' | b'z' if at + 1 == bytes.len() => 0,
        sign @ (b'+' | b'-') if at + 6 == bytes.len() && is(at + 3, b":") => {
            let (hours, minutes) = (number(at + 1, at + 3)?, number(at + 4, at + 6)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let seconds = hours * 3600 + minutes * 60;
            if *sign == b'+' { seconds } else { -seconds }
        }
        _ => return None,
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// The RFC 3339 text of a moment, in UTC.
pub fn rfc3339(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Days since 1970-01-01 of a date of the Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date of a number of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let of_year = day_of_era - (365 * of_era + of_era / 4 - of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;

    const BAT: &str = "3f2a9c1d5e7b80423f2a9c1d5e7b80423f2a9c1d5e7b80423f2a9c1d5e7b8042";

    #[test]
    fn paths_follow_the_contract() {
        assert_eq!(TEAM, "team");
        assert_eq!(RESET_IDENTITY, "team/identity/reset");
        assert_eq!(WORKSPACES, "team/workspaces");
        assert_eq!(JOIN, "team/join");
        assert_eq!(workspace_path("w_1"), "team/workspaces/w_1");
        assert_eq!(invite_path("w_1"), "team/workspaces/w_1/invite");
        assert_eq!(close_invite_path("w_1"), "team/workspaces/w_1/invite/close");
        assert_eq!(join_request_path("j_1"), "team/joins/j_1");
        assert_eq!(member_path("w_1", BAT), format!("team/workspaces/w_1/members/{BAT}"));
        assert_eq!(leave_path("w_1"), "team/workspaces/w_1/leave");
        assert_eq!(channel_path("w_1"), "team/workspaces/w_1/channel");
        assert_eq!(
            channel_after_path("w_1", 41),
            "team/workspaces/w_1/channel?after=41&limit=200"
        );
        assert_eq!(draft_path("w_1", "d_1"), "team/workspaces/w_1/drafts/d_1");
        assert_eq!(share_path("w_1"), "team/workspaces/w_1/share");
        assert_eq!(unshare_path("w_1", "s_1"), "team/workspaces/w_1/shared/s_1/unshare");
        assert_eq!(fetch_path("w_1", "s_1"), "team/workspaces/w_1/shared/s_1/fetch");
        assert_eq!(open_path("w_1", "s_1"), "team/workspaces/w_1/shared/s_1/open");
        assert_eq!(
            overlap_path("w_1", "iss 7"),
            "team/workspaces/w_1/overlap?issue=iss%207"
        );
        // An id is one segment of the path, whatever is in it.
        assert_eq!(workspace_path("a/b?c"), "team/workspaces/a%2Fb%3Fc");
    }

    #[test]
    fn bodies_follow_the_contract() {
        assert_eq!(LinkPatch::default().body(), json!({}));
        assert_eq!(LinkPatch::switch(true).body(), json!({ "on": true }));
        let all = LinkPatch {
            on: Some(false),
            port: Some(8790),
            address: Some("192.168.1.20".into()),
            device_name: Some("Mac of Bat".into()),
        };
        assert_eq!(
            all.body(),
            json!({ "on": false, "port": 8790, "address": "192.168.1.20", "device_name": "Mac of Bat" })
        );
        assert_eq!(
            new_workspace_body("p1", "cart-demo"),
            json!({ "project_id": "p1", "name": "cart-demo" })
        );
        assert_eq!(agents_read_body(false), json!({ "agents_read": false }));
        assert_eq!(rename_body("cart"), json!({ "name": "cart" }));
        assert_eq!(
            join_body("argus-team:ab", "ABC123", "Saraa", "p1"),
            json!({ "link": "argus-team:ab", "code": "ABC123", "name": "Saraa", "project_id": "p1" })
        );
        assert_eq!(refuse_body(), json!({ "admit": false }));
        assert_eq!(remove_body(), json!({ "remove": true }));
        assert_eq!(say_body("Hello"), json!({ "text": "Hello" }));
        assert_eq!(draft_body(true), json!({ "do": "post" }));
        assert_eq!(draft_body(false), json!({ "do": "drop" }));
        assert_eq!(share_body("feat/x"), json!({ "branch": "feat/x" }));
        assert_eq!(nothing(), json!({}));
    }

    #[test]
    fn nobody_is_made_an_admin() {
        assert_eq!(admit_body(VIEWER), json!({ "admit": true, "role": "viewer" }));
        assert_eq!(admit_body(PARTICIPANT), json!({ "admit": true, "role": "participant" }));
        assert_eq!(admit_body(ADMIN), json!({ "admit": true, "role": "viewer" }));
        assert_eq!(admit_body("owner"), json!({ "admit": true, "role": "viewer" }));
        assert_eq!(role_body(ADMIN), json!({ "role": "viewer" }));
        assert_eq!(role_body(PARTICIPANT), json!({ "role": "participant" }));
    }

    #[test]
    fn a_time_is_read_with_its_offset() {
        assert_eq!(unix_of("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_of("2026-12-29T10:42:07Z"), Some(1_798_540_927));
        assert_eq!(unix_of("2026-12-29T10:42:07.250Z"), Some(1_798_540_927));
        assert_eq!(unix_of("2026-12-29T18:42:07+08:00"), Some(1_798_540_927));
        assert_eq!(unix_of("2026-12-29T05:12:07-05:30"), Some(1_798_540_927));
        assert_eq!(unix_of("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(unix_of("1969-12-31T23:59:59Z"), Some(-1));
        for odd in [
            "",
            "yesterday",
            "2026-12-29",
            "2026-12-29T10:42:07",
            "2026-13-29T10:42:07Z",
            "2026-12-29T24:42:07Z",
            "2026-12-29T10:42:07.Z",
            "2026-12-29T10:42:07+0800",
            "2026-12-29T10:42:07Zjunk",
            "２０２６-12-29T10:42:07Z",
        ] {
            assert_eq!(unix_of(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_moment_is_written_and_read_back() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_798_540_927), "2026-12-29T10:42:07Z");
        assert_eq!(rfc3339(-1), "1969-12-31T23:59:59Z");
        for seconds in [0, 951_782_400, 1_709_164_800, 1_798_540_927, 4_102_444_800, -86_401] {
            assert_eq!(unix_of(&rfc3339(seconds)), Some(seconds));
        }
    }

    #[test]
    fn an_answer_with_less_and_with_more_is_read() {
        // An engine that sends less: everything takes its default.
        let link: TeamLink = from_value(&json!({ "on": true }));
        assert!(link.on && link.workspaces.is_empty() && link.address.is_none());
        // One that sends more, and kinds this version does not know: the rest is read.
        let workspace: Workspace = from_value(&json!({
            "id": "w_1", "role": "owner", "later": { "a": 1 },
            "members": [{ "id": BAT, "name": "Bat", "state": "busy", "later": true,
                          "worktrees": [{ "name": "cart", "changed_count": "3" }],
                          "running": [{ "issue": 12, "agent": "codex", "task": 2, "of": 5 }] }],
            "shared": [{ "id": "s_1", "fetched": { "ref": "refs/argus/team/bat/x", "head": "ab" },
                         "transfer": null, "worktree": null }],
            "drafts": "none",
        }));
        assert_eq!(workspace.members[0].state, "busy");
        assert_eq!(workspace.members[0].worktrees[0].changed_count, 3);
        assert_eq!(workspace.members[0].running[0].of, 5);
        assert_eq!(
            workspace.shared[0].fetched.as_ref().unwrap().name,
            "refs/argus/team/bat/x"
        );
        assert!(workspace.drafts.is_empty());
        assert!(
            !workspace.is_admin() && !workspace.takes_part(),
            "an unknown role may nothing"
        );
        let channel: Channel = from_value(&json!({
            "posts": [{ "seq": 3, "kind": "wave", "text": "hi",
                        "author": { "kind": "robot", "name": "X" }, "refs": { "issue": 4, "later": 1 } }],
            "last_seq": 3,
        }));
        assert_eq!(
            (channel.posts[0].kind.as_str(), channel.posts[0].refs.issue),
            ("wave", Some(4))
        );
        assert_eq!(channel.posts[0].author.agent, None);
    }

    #[test]
    fn the_role_says_what_this_computer_may_do() {
        let of = |role: &str| Workspace {
            role: role.into(),
            ..Default::default()
        };
        assert!(of(ADMIN).is_admin() && of(ADMIN).takes_part());
        assert!(!of(PARTICIPANT).is_admin() && of(PARTICIPANT).takes_part());
        assert!(!of(VIEWER).is_admin() && !of(VIEWER).takes_part());
    }

    #[test]
    fn removed_closed_and_left_are_read_and_missing_from_an_engine_that_does_not_say_them() {
        let before: Workspace = from_value(&json!({ "id": "w_1", "role": "participant",
            "members": [{ "id": BAT, "name": "Bat", "role": "admin", "state": "away" }] }));
        assert!(!before.removed && !before.closed && !before.members[0].left);
        assert!(before.takes_part());
        let closed: Workspace = from_value(&json!({ "id": "w_1", "role": "participant", "closed": true,
            "members": [{ "id": BAT, "name": "Bat", "role": "admin", "state": "away", "left": true }] }));
        assert!(closed.closed && !closed.removed && closed.members[0].left);
        assert!(closed.takes_part(), "the members that stay still post to each other");
        let removed: Workspace = from_value(&json!({ "id": "w_1", "role": "participant", "removed": true }));
        assert!(
            removed.removed && !removed.takes_part(),
            "a removed computer posts nothing"
        );
        let link: TeamLink = from_value(&json!({
            "workspaces": [{ "id": "w_1", "project_id": "p1", "removed": true }, { "id": "w_2", "project_id": "p2" }],
            "joining": [{ "id": "j_1", "state": "waiting", "project_id": "p2" }, { "id": "j_2", "state": "failed" }],
        }));
        assert!(link.workspaces[0].removed && !link.workspaces[1].removed && !link.workspaces[1].closed);
        assert_eq!(link.joining[0].project_id.as_deref(), Some("p2"));
        assert_eq!(link.joining[1].project_id, None);
    }

    #[test]
    fn online_is_counted_in_one_way_and_this_computer_only_while_its_link_listens() {
        let member = |id: &str, state: &str, me: bool, left: bool| Member {
            id: id.into(),
            state: state.into(),
            me,
            left,
            ..Default::default()
        };
        let workspace = Workspace {
            members: vec![
                member("a", "online", false, false),
                member("b", "online", true, false),
                member("c", "away", false, false),
                member("d", "online", false, true),
            ],
            ..Default::default()
        };
        assert_eq!(workspace.online(true), 2);
        // The link is off: the engine still calls this computer online, no teammate sees it.
        assert_eq!(workspace.online(false), 1);
        assert_eq!(workspace.presence_of(&workspace.members[1], false), presence::AWAY);
        assert_eq!(workspace.presence_of(&workspace.members[1], true), presence::ONLINE);
        assert_eq!(workspace.presence_of(&workspace.members[0], false), presence::ONLINE);
        assert_eq!(workspace.presence_of(&workspace.members[3], true), presence::LEFT);
        let removed = Workspace {
            removed: true,
            ..workspace.clone()
        };
        assert_eq!(removed.presence_of(&removed.members[1], true), presence::AWAY);
        // An engine that says it itself is taken at its word.
        let away = Workspace {
            members: vec![member("b", "away", true, false)],
            ..Default::default()
        };
        assert_eq!((away.online(true), away.online(false)), (0, 0));
    }

    #[test]
    fn the_workspace_of_a_project_is_found() {
        let link: TeamLink = from_value(&json!({
            "workspaces": [{ "id": "w_1", "project_id": "p1" }, { "id": "w_2", "project_id": "p2" }],
        }));
        assert_eq!(link.workspace_of("p2").map(|w| w.id.as_str()), Some("w_2"));
        assert!(link.workspace_of("p3").is_none());
    }
}

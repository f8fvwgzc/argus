//! The sample answers of the team link (`ARGUS_DESKTOP_FIXTURES=1`), called by
//! `projects/fixtures.rs` for every path under `team`.
//!
//! | Path | File |
//! |---|---|
//! | `team` | `team.json` (`refused` in it: an engine that does not know the path) |
//! | `team/workspaces/<id>` | `team-workspace-<id>.json` |
//! | `team/workspaces/<id>/channel[?after=S&limit=N]` | `team-channel-<id>.json` (none: nothing was said) |
//! | `team/workspaces/<id>/overlap?issue=I` | the overlaps of `team-workspace-<id>.json` |
//!
//! The default folder is the computer of Saraa, a participant of the workspace of `shop-mono`.
//! Each other state is a small folder (`desktop/fixtures/team-*`) with what is different: the
//! admin's computer with someone who asks to join, a viewer's, the link off, requests of this
//! computer that look for their host or wait, a link that cannot listen, a workspace that was
//! just made, a computer that is in two workspaces, an older engine. `there-*` is the computer of a
//! member whose agent works where the code is, `core-*` the one that has the code
//! (`samples_core.rs`), and `link-*` are computers that do not find each other. The files without
//! `warnings` are answers of an engine that knows neither.
//!
//! **Times.** The files were written down at the moment their `now` names. They are moved by
//! whole days, so that the newest post is of today or yesterday and every post keeps its hour.
//!
//! **Changes.** What the page, its dialogs and Settings > Team link can do is answered as the
//! engine answers it and kept in memory ([`Changes`]) until the app quits: a post, a draft that
//! is posted or dropped, a branch that is shared, fetched (it arrives after three more
//! questions), opened or no longer shared, a request to join that is admitted or refused, a
//! role, a member who is removed, an invite that is opened or closed, a workspace that is made
//! or left, the switch, the address, the port and the name of the link, and a new identity.
//!
//! **Invites.** The link and the code of a sample invite are made up and reach no computer. An
//! invite that a file has open ends seven minutes from now, at any hour the samples run.
//!
//! **Overlap of an issue.** `overlap?issue=I` answers with the overlaps of the worktree that
//! ends in the number of that issue (`iss07shop` works in `shop-mono-7`); any other issue has
//! none.
//!
//! **Joining.** `POST team/join` looks for its host during the next question of `GET team`,
//! waits for two more and is then let in as a viewer of a workspace of two. Three codes stand for
//! what else can happen: `000000` is the wrong code (it fails at once), `111111` is refused by the
//! admin after the wait, and with `222222` nobody answers at all.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::branches::samples as branches;
use super::{samples_core as core, samples_work as work};
use crate::api::ApiError;
use crate::api::team::{self, rfc3339, unix_of};

/// The longest post, in characters.
const POST_MAX: usize = 4_000;
/// How often a workspace is asked for until a branch that is fetched has arrived.
const ARRIVES_AFTER: u32 = 3;
/// What a branch on its way has of bytes for each question since.
const BYTES_A_STEP: i64 = 412_000;

/// What the samples keep of the changes to a workspace.
#[derive(Debug, Default)]
pub struct Changes {
    /// What was posted here, by workspace.
    posts: BTreeMap<String, Vec<Value>>,
    /// Drafts that were posted or dropped.
    drafts: BTreeSet<String>,
    /// Shared branches that were fetched here, with how often the workspace was asked for since.
    fetched: BTreeMap<String, u32>,
    /// Shared branches and the worktree each was opened in.
    opened: BTreeMap<String, String>,
    /// Branches that are no longer shared.
    unshared: BTreeSet<String>,
    /// Requests to join that were answered.
    joins: BTreeSet<String>,
    /// Workspaces that were left.
    left: BTreeSet<String>,
    /// What was set of the link: `on`, `port`, `address`, `device_name`.
    link: BTreeMap<String, Value>,
    /// How often this computer got a new identity. Each time it left every workspace.
    resets: u32,
    /// Workspaces that were made or joined here, by their id.
    made: BTreeMap<String, Value>,
    /// Members that were let in, by workspace.
    admitted: BTreeMap<String, Vec<Value>>,
    /// The roles that were given: workspace and member.
    roles: BTreeMap<(String, String), String>,
    /// Members that were removed: workspace and member.
    removed: BTreeSet<(String, String)>,
    /// The invite of a workspace, or nothing once it was closed.
    invites: BTreeMap<String, Value>,
    /// Branches that were shared here, by workspace.
    shared: BTreeMap<String, Vec<Value>>,
    /// Whether the agents read a workspace, where that was set.
    agents_read: BTreeMap<String, bool>,
    /// Whether the open changes are shown to its members, where that was set.
    show_open: BTreeMap<String, bool>,
    /// The names that were given to workspaces.
    names: BTreeMap<String, String>,
    /// What this computer asked to join.
    asked: Vec<Asked>,
    /// Requests of the files that were stopped, or that another one took the place of.
    stopped: BTreeSet<String>,
    /// The branches of the workspaces, as they were changed here.
    branches: branches::Held,
    /// Their repositories and the own agent, as they were changed here.
    work: work::Held,
    /// Whether agents of members work on this computer, as it was decided here.
    core: core::Held,
    /// Counts what was made here, for ids.
    count: u32,
}

/// A request of this computer to join.
#[derive(Debug)]
struct Asked {
    id: String,
    /// How often `GET team` was asked for since.
    seen: u32,
    /// The admin lets it in; else the admin refuses.
    admitted: bool,
    /// Nobody answers.
    silent: bool,
    /// The workspace it is in, once it is.
    workspace: Option<String>,
}

impl Changes {
    pub const fn new() -> Self {
        Self {
            posts: BTreeMap::new(),
            drafts: BTreeSet::new(),
            fetched: BTreeMap::new(),
            opened: BTreeMap::new(),
            unshared: BTreeSet::new(),
            joins: BTreeSet::new(),
            left: BTreeSet::new(),
            link: BTreeMap::new(),
            resets: 0,
            made: BTreeMap::new(),
            admitted: BTreeMap::new(),
            roles: BTreeMap::new(),
            removed: BTreeSet::new(),
            invites: BTreeMap::new(),
            shared: BTreeMap::new(),
            agents_read: BTreeMap::new(),
            show_open: BTreeMap::new(),
            names: BTreeMap::new(),
            asked: Vec::new(),
            stopped: BTreeSet::new(),
            branches: branches::Held::new(),
            work: work::Held::new(),
            core: core::Held::new(),
            count: 0,
        }
    }

    /// The next number for an id that is made here.
    fn next(&mut self) -> u32 {
        self.count += 1;
        self.count
    }
}

/// Reads a file of the samples by its name.
pub type Read<'a> = &'a dyn Fn(&str) -> Result<Value, ApiError>;

pub(super) fn refused(status: u16, message: &str) -> ApiError {
    ApiError::Status {
        status,
        message: message.to_string(),
    }
}

pub(super) fn file_name(kind: &str, id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("team-{kind}-{id}.json")
}

/// A file of the team with its times moved to these days. `refused` in it stands for an answer
/// that is an error.
pub(super) fn read_moved(read: Read, name: &str, now: i64) -> Result<Value, ApiError> {
    let mut answer = read(name)?;
    if let Some(error) = answer.get("refused") {
        return Err(refused(
            error["status"].as_u64().unwrap_or(500) as u16,
            error["error"].as_str().unwrap_or_default(),
        ));
    }
    let written = answer["now"].as_str().and_then(unix_of).unwrap_or(now);
    move_times(&mut answer, (now - written).div_euclid(86_400) * 86_400);
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("now");
    }
    Ok(answer)
}

/// Moves every time of the contract by `later` seconds.
fn move_times(value: &mut Value, later: i64) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(|value| move_times(value, later)),
        Value::Object(fields) => {
            for (key, value) in fields {
                let is_time = matches!(
                    key.as_str(),
                    "at" | "asked_at"
                        | "last_seen"
                        | "shared_at"
                        | "expires_at"
                        | "made_at"
                        | "started_at"
                        | "since"
                        | "until"
                );
                match value.as_str().and_then(unix_of).filter(|_| is_time) {
                    Some(at) => *value = Value::from(rfc3339(at + later)),
                    None => move_times(value, later),
                }
            }
        }
        _ => {}
    }
}

/// How often `GET team` is asked for until a request to join is answered.
const ANSWERED_AFTER: u32 = 3;
/// And until the host has answered at all.
const REACHED_AFTER: u32 = 1;
/// The computer the samples ask to join, and its workspace.
const HOST: &str = "192.168.1.20:8788";
const HOST_WORKSPACE: &str = "cart-demo";
/// The admin of that workspace.
const HOST_ADMIN: &str = "3f2a9c1d5e7b8042a6c1d9e03b57f1487c2e0a94d6b3185f29e7c40a8d5b61f3";
/// The code that is not the one of the invite, the one whose request the admin refuses, and the one
/// whose host does not answer.
const WRONG_CODE: &str = "000000";
const REFUSED_CODE: &str = "111111";
const SILENT_CODE: &str = "222222";
/// What the engine says of a host that does not answer.
const SILENT: &str = "192.168.1.20 does not answer. Look at that computer: macOS may ask there whether Argus may use \
                      the network. Click Allow. Is Argus open there, and is the invite still open? A firewall on \
                      that computer can stop it too. It also works the other way round: make the workspace on this \
                      computer and invite that one.";
/// The link of a sample invite.
const INVITE_LINK: &str = "argus-team:O5PWGYLSOQ5GGYLSOQWWIZLNN4XDCOJSFYYTMOBOGEXDEMB2HA3TQOB2GNTDEYJZMMYWINLFG5RDQMBU\
                           GJQTMYZRMQ4WKMBTMI2TOZRRGQ4DOYZSMUYGCOJUMQ3GEMZRHA2WMMRZMU3WGNBQME4GINLCGYYWMMY";
/// The longest name of a workspace and of a computer, in characters.
const NAME_MAX: usize = 60;

/// The fingerprint after `resets` new identities: the same letters, turned.
fn turned(fingerprint: &str, resets: u32) -> String {
    let at = (resets as usize * 8) % fingerprint.len().max(1);
    format!("{}{}", &fingerprint[at..], &fingerprint[..at])
}

fn link(read: Read, changes: &Changes, now: i64) -> Result<Value, ApiError> {
    let mut link = read_moved(read, "team.json", now)?;
    for (key, value) in &changes.link {
        link[key.as_str()] = value.clone();
    }
    if changes.resets > 0 {
        let old = link["fingerprint"].as_str().unwrap_or_default().to_string();
        link["fingerprint"] = Value::from(turned(&old, changes.resets));
        (link["joins"], link["joining"]) = (json!([]), json!([]));
    }
    // Another port is free: what the files say about the port they name holds for that one only.
    if changes.link.contains_key("port") {
        link["error"] = Value::Null;
    }
    // An address of the network this computer is in now: the link goes on there.
    if changes.link.contains_key("address") && link["moved"].is_object() {
        (link["moved"], link["error"]) = (Value::Null, Value::Null);
    }
    let on = link["on"] == true && link["address"].is_string() && link["error"].is_null();
    link["listening"] = Value::from(on);
    let mut rows: Vec<Value> = link["workspaces"].as_array().cloned().unwrap_or_default();
    if changes.resets > 0 {
        rows.clear();
    }
    for (id, made) in &changes.made {
        rows.push(json!({ "id": id, "name": made["name"], "project_id": made["project_id"], "role": made["role"] }));
    }
    rows.retain(|row| !changes.left.contains(row["id"].as_str().unwrap_or_default()));
    for row in &mut rows {
        // The numbers of a row are those of its workspace as it is now.
        let Ok(workspace) = workspace(read, changes, row["id"].as_str().unwrap_or_default(), now) else {
            continue;
        };
        // As the engine counts: a member who left is no member any more, and this computer is
        // online only while its link listens and the admin did not remove it.
        let members = workspace["members"].as_array().cloned().unwrap_or_default();
        let removed = workspace["removed"] == true;
        let here = |m: &&Value| m["state"] == team::presence::ONLINE && (m["me"] != true || (on && !removed));
        let online = members.iter().filter(|m| m["left"] != true).filter(here).count();
        row["name"] = workspace["name"].clone();
        row["members"] = Value::from(members.iter().filter(|m| m["left"] != true).count());
        row["online"] = Value::from(online);
        row["last_seq"] = workspace["last_seq"].clone();
        let list = |key: &str| workspace[key].as_array().cloned().unwrap_or_default();
        let repos = list("repos").into_iter().map(|repo| {
            json!({ "id": repo["id"], "name": repo["name"], "kind": repo["kind"], "project_id": repo["project_id"] })
        });
        row["repos"] = repos.collect();
        row["branches"] = list("branches")
            .iter()
            .filter(|branch| branch["state"] == "open")
            .count()
            .into();
        row["agent"] = workspace["agent"].clone();
        if workspace["needs"].is_number() {
            row["needs"] = workspace["needs"].clone();
        }
        if removed {
            row["removed"] = Value::from(true);
        }
    }
    link["workspaces"] = Value::from(rows);
    if let Some(joins) = link["joins"].as_array_mut() {
        joins.retain(|join| !changes.joins.contains(join["id"].as_str().unwrap_or_default()));
    }
    let says_why = knows_guests(&link);
    if let Some(joining) = link["joining"].as_array_mut() {
        joining.retain(|joining| !changes.stopped.contains(joining["id"].as_str().unwrap_or_default()));
        joining.extend(changes.asked.iter().map(|asked| {
            let state = match (asked.seen > ANSWERED_AFTER && !asked.silent, asked.admitted) {
                (false, _) => team::state::WAITING,
                (true, true) => team::state::JOINED,
                (true, false) => team::state::REFUSED,
            };
            let tried = asked.seen > REACHED_AFTER;
            let mut joining = json!({
                "id": asked.id, "workspace_name": HOST_WORKSPACE, "project_id": "", "host": HOST,
                "state": state, "reached": tried && !asked.silent, "why": null,
            });
            if says_why {
                joining["hint"] = if tried && asked.silent {
                    SILENT.into()
                } else {
                    Value::Null
                };
                joining["can_stop"] = (state == team::state::WAITING).into();
            }
            joining
        }));
    }
    Ok(link)
}

/// The files are those of an engine that lets agents work at a member, and says why nobody answers.
fn knows_guests(link: &Value) -> bool {
    link["warnings"].is_array()
}

/// This computer as the first member of a workspace it made, or as the member it joined as.
fn member_of(link: &Value, role: &str, now: i64) -> Value {
    json!({
        "id": link["fingerprint"], "name": person_name(link), "role": role, "me": true,
        "state": team::presence::ONLINE, "last_seen": rfc3339(now), "worktrees": [], "running": [],
    })
}

/// The name of the person at this computer: the name of the computer without "Mac of".
fn person_name(link: &Value) -> String {
    let device = link["device_name"].as_str().unwrap_or_default().trim();
    device.strip_prefix("Mac of ").unwrap_or(device).to_string()
}

/// The workspace of the files, or one that was made here, as the changes left it.
fn workspace(read: Read, changes: &Changes, id: &str, now: i64) -> Result<Value, ApiError> {
    let gone = || refused(404, "no such workspace");
    if changes.left.contains(id) {
        return Err(gone());
    }
    let mut workspace = match changes.made.get(id) {
        Some(made) => made.clone(),
        None if changes.resets > 0 => return Err(gone()),
        None => read_moved(read, &file_name("workspace", id), now).map_err(|_| gone())?,
    };
    if let Some(drafts) = workspace["drafts"].as_array_mut() {
        drafts.retain(|draft| !changes.drafts.contains(draft["id"].as_str().unwrap_or_default()));
    }
    if let Some(members) = workspace["members"].as_array_mut() {
        members.extend(changes.admitted.get(id).into_iter().flatten().cloned());
        let key = |member: &Value| (id.to_string(), member["id"].as_str().unwrap_or_default().to_string());
        members.retain(|member| !changes.removed.contains(&key(member)));
        for member in members {
            if let Some(role) = changes.roles.get(&key(member)) {
                member["role"] = Value::from(role.as_str());
            }
        }
    }
    if let Some(invite) = changes.invites.get(id) {
        workspace["invite"] = invite.clone();
    } else if workspace["invite"]["open"] == true {
        // An invite that a sample has open stays open at every hour of the day: it ends seven
        // minutes from now on this computer's clock.
        workspace["invite"]["expires_at"] = Value::from(rfc3339(crate::ui::widgets::unix_now() + 420));
    }
    if let Some(name) = changes.names.get(id) {
        workspace["name"] = Value::from(name.as_str());
    }
    if let Some(read) = changes.agents_read.get(id) {
        workspace["agents_read"] = Value::from(*read);
    }
    if let Some(show) = changes.show_open.get(id) {
        workspace["show_open"] = Value::from(*show);
    }
    if let Some(shared) = workspace["shared"].as_array_mut() {
        shared.extend(changes.shared.get(id).into_iter().flatten().cloned());
        shared.retain(|branch| !changes.unshared.contains(branch["id"].as_str().unwrap_or_default()));
        for branch in shared {
            let sid = branch["id"].as_str().unwrap_or_default().to_string();
            match changes.fetched.get(&sid) {
                Some(asked) if *asked > ARRIVES_AFTER => {
                    let name = format!(
                        "refs/argus/team/{}/{}",
                        branch["member_name"].as_str().unwrap_or_default().to_lowercase(),
                        branch["branch"].as_str().unwrap_or_default()
                    );
                    branch["fetched"] = json!({ "ref": name, "head": branch["head"], "at": rfc3339(now) });
                    branch["transfer"] = Value::Null;
                }
                Some(asked) => {
                    let bytes = i64::from(*asked) * BYTES_A_STEP;
                    branch["transfer"] = json!({ "state": team::state::FETCHING, "bytes": bytes, "why": null });
                }
                None => {}
            }
            if let Some(worktree) = changes.opened.get(&sid) {
                branch["worktree"] = Value::from(worktree.as_str());
            }
        }
    }
    changes.branches.lay_over(id, &mut workspace);
    changes.work.lay_over(id, &mut workspace);
    changes.core.lay_over(id, &mut workspace);
    let more = changes.posts.get(id).map_or(0, Vec::len) as i64;
    workspace["last_seq"] = Value::from(workspace["last_seq"].as_i64().unwrap_or(0) + more);
    Ok(workspace)
}

/// The posts of the files and what was posted here since, each with whether it is of this
/// computer.
fn channel(read: Read, changes: &Changes, id: &str, now: i64) -> Result<Vec<Value>, ApiError> {
    let me = workspace(read, changes, id, now)?["me"].clone();
    let mut posts = match read_moved(read, &file_name("channel", id), now) {
        Ok(mut channel) => channel["posts"].take().as_array().cloned().unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    posts.extend(changes.posts.get(id).into_iter().flatten().cloned());
    for post in &mut posts {
        post["author"]["me"] = Value::from(post["author"]["member"] == me);
    }
    Ok(posts)
}

fn query_text<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn query_number(query: &str, key: &str) -> Option<i64> {
    let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.filter(|(k, _)| *k == key).find_map(|(_, v)| v.parse().ok())
}

/// The answer of a `GET` under `team`. `now` is the moment the samples stand for.
pub fn answer(read: Read, changes: &mut Changes, segments: &[&str], query: &str, now: i64) -> Result<Value, ApiError> {
    match segments {
        ["team"] => {
            // A request to join is nearer to its answer with every question.
            let me = link(read, changes, now)?;
            for at in 0..changes.asked.len() {
                changes.asked[at].seen = changes.asked[at].seen.saturating_add(1);
                let asked = &changes.asked[at];
                let comes_in = asked.admitted && !asked.silent;
                if asked.seen > ANSWERED_AFTER && comes_in && asked.workspace.is_none() {
                    let id = format!("w_{}", asked.id);
                    let admin = json!({
                        "id": HOST_ADMIN, "name": "Bat", "role": team::ADMIN, "me": false,
                        "state": team::presence::ONLINE, "last_seen": rfc3339(now), "worktrees": [], "running": [],
                    });
                    let made = json!({
                        "id": id, "name": HOST_WORKSPACE, "project_id": "", "role": team::VIEWER,
                        "admin": HOST_ADMIN, "me": me["fingerprint"], "agents_read": true, "invite": null,
                        "members": [admin, member_of(&me, team::VIEWER, now)],
                        "shared": [], "overlaps": [], "drafts": [], "last_seq": 0,
                    });
                    changes.made.insert(id.clone(), made);
                    changes.asked[at].workspace = Some(id);
                }
            }
            link(read, changes, now)
        }
        ["team", "workspaces", id] => {
            let answer = workspace(read, changes, id, now)?;
            // A branch on its way has come nearer with every question.
            for asked in changes.fetched.values_mut() {
                *asked = asked.saturating_add(1);
            }
            changes.branches.asked_again(id);
            Ok(answer)
        }
        ["team", "workspaces", id, "agent", "turns", rest @ ..] => {
            workspace(read, changes, id, now)?;
            work::turns(read, id, rest.first().copied(), now)
        }
        ["team", "workspaces", id, "diff"] => branches::diff(read, &mut changes.branches, id, query),
        ["team", "workspaces", id, "channel"] => {
            let mut posts = channel(read, changes, id, now)?;
            let last = posts.iter().filter_map(|post| post["seq"].as_i64()).max().unwrap_or(0);
            let after = query_number(query, "after").unwrap_or(0);
            posts.retain(|post| post["seq"].as_i64().is_some_and(|seq| seq > after));
            let limit = query_number(query, "limit").filter(|n| *n > 0).unwrap_or(200) as usize;
            posts.truncate(limit);
            Ok(json!({ "posts": posts, "last_seq": last }))
        }
        ["team", "workspaces", id, "overlap"] => {
            let workspace = workspace(read, changes, id, now)?;
            // The overlaps of the worktree of the issue asked about: `iss07shop` works in
            // `shop-mono-7`. An issue the sample has no worktree for overlaps with nobody.
            let issue = query_text(query, "issue").unwrap_or_default();
            let number: String = issue
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let ending = number.parse::<u32>().ok().map(|n| format!("-{n}"));
            let mut overlaps = workspace["overlaps"].as_array().cloned().unwrap_or_default();
            overlaps.retain(|overlap| {
                let worktree = overlap["worktree"].as_str().unwrap_or_default();
                ending.as_deref().is_some_and(|ending| worktree.ends_with(ending))
            });
            Ok(json!({ "overlaps": overlaps }))
        }
        _ => Err(refused(400, "no such endpoint")),
    }
}

/// The projects a workspace is made with.
fn projects_of(body: &Value) -> Vec<String> {
    let named = body["project_ids"].as_array().into_iter().flatten();
    let all = named.chain(body.get("project_id")).filter_map(Value::as_str);
    all.map(str::trim)
        .filter(|id| !id.is_empty())
        .map(String::from)
        .collect()
}

/// The name of a project of this computer.
fn project_name(read: Read, project: &str) -> Option<String> {
    let all = read("projects.json").ok()?;
    let mut all = all["projects"].as_array()?.iter();
    let found = all.find(|known| known["id"] == project)?;
    found["name"].as_str().map(str::to_string)
}

/// Whether a row of `GET team` or a workspace has a repository a project stands for.
fn has_project(row: &Value, project: &str) -> bool {
    let mut repos = row["repos"].as_array().into_iter().flatten();
    row["project_id"] == project || repos.any(|repo| repo["project_id"] == project)
}

/// The member of a workspace that this computer is.
fn myself(workspace: &Value) -> Value {
    let mut members = workspace["members"].as_array().into_iter().flatten();
    members.find(|member| member["me"] == true).cloned().unwrap_or_default()
}

fn takes_part(workspace: &Value) -> bool {
    matches!(workspace["role"].as_str(), Some(team::ADMIN | team::PARTICIPANT))
}

/// Writes a post of this computer down; `agent`: the words are its agent's.
fn add_post(
    read: Read,
    changes: &mut Changes,
    id: &str,
    text: &str,
    agent: Option<&str>,
    now: i64,
) -> Result<Value, ApiError> {
    let workspace = workspace(read, changes, id, now)?;
    let me = myself(&workspace);
    let seq = channel(read, changes, id, now)?
        .iter()
        .filter_map(|post| post["seq"].as_i64())
        .max()
        .unwrap_or(0)
        + 1;
    let post = json!({
        "seq": seq,
        "id": format!("p_{seq:04}"),
        "at": rfc3339(crate::ui::widgets::unix_now()),
        "kind": if agent.is_some() { team::post::NOTE } else { team::post::SAY },
        "text": text,
        "author": {
            "member": workspace["me"],
            "name": me["name"],
            "kind": if agent.is_some() { team::author::AGENT } else { team::author::PERSON },
            "agent": agent,
            "me": true,
        },
        "refs": {},
    });
    changes.posts.entry(id.to_string()).or_default().push(post.clone());
    Ok(post)
}

/// What a `POST` under `team` answers, and keeps of it in `changes`.
pub fn change(read: Read, changes: &mut Changes, segments: &[&str], body: &Value, now: i64) -> Result<Value, ApiError> {
    let ok = || Ok(json!({ "ok": true }));
    let text_of = |key: &str| body[key].as_str().unwrap_or_default().trim().to_string();
    let too_long = |key: &str, text: &str| {
        let n = text.chars().count();
        (n > NAME_MAX).then(|| {
            refused(
                400,
                &format!("`{key}` has {n} characters, at most {NAME_MAX} are allowed"),
            )
        })
    };
    match segments {
        ["team", "workspaces", id, "core", ..] => {
            let shown = workspace(read, changes, id, now)?;
            core::change(&mut changes.core, &shown, &segments[3..], body)?;
            workspace(read, changes, id, now)
        }
        ["team", "workspaces", id, "repos" | "agent" | "agents", ..] => {
            let shown = workspace(read, changes, id, now)?;
            let names = |project: &str| project_name(read, project);
            work::change(&mut changes.work, &shown, &segments[3..], body, &names, now)?;
            if segments[3..] == ["repos"] && shown.get("core").is_some() {
                changes.core.keep(id, body);
            }
            workspace(read, changes, id, now)
        }
        ["team", "agents", "stop"] => ok(),
        ["team", "workspaces", id, "branches", rest @ ..] => {
            let workspace = workspace(read, changes, id, now)?;
            branches::change(&mut changes.branches, &workspace, rest, body, now)
        }
        ["team"] => {
            let now_link = link(read, changes, now)?;
            let mut set: BTreeMap<String, Value> = BTreeMap::new();
            if let Some(port) = body.get("port") {
                match port.as_i64() {
                    Some(port) if (1024..=65_535).contains(&port) => set.insert("port".into(), port.into()),
                    _ => return Err(refused(400, "`port` must be a number from 1024 to 65535")),
                };
            }
            if let Some(address) = body.get("address") {
                let known = now_link["addresses"].as_array().into_iter().flatten();
                if !known.clone().any(|a| a["ip"] == *address) {
                    return Err(refused(400, "`address` is not an address of this computer"));
                }
                set.insert("address".into(), address.clone());
            }
            if body.get("device_name").is_some() {
                let name = text_of("device_name");
                if name.is_empty() {
                    return Err(refused(400, "`device_name` is empty"));
                }
                if let Some(error) = too_long("device_name", &name) {
                    return Err(error);
                }
                set.insert("device_name".into(), name.into());
            }
            if let Some(on) = body.get("on") {
                let Some(on) = on.as_bool() else {
                    return Err(refused(400, "`on` must be true or false"));
                };
                let address = set.get("address").unwrap_or(&now_link["address"]);
                if on && !address.is_string() {
                    return Err(refused(
                        400,
                        "`address` is not set: choose the address the link listens on",
                    ));
                }
                set.insert("on".into(), on.into());
            }
            changes.link.extend(set);
            link(read, changes, now)
        }
        ["team", "identity", "reset"] => {
            changes.resets += 1;
            changes.made.clear();
            changes.asked.clear();
            link(read, changes, now)
        }
        ["team", "workspaces"] => {
            let name = text_of("name");
            let now_link = link(read, changes, now)?;
            let projects = projects_of(body);
            let Some(project) = projects.first().cloned() else {
                return Err(refused(400, "`project_ids` is empty"));
            };
            let rows = now_link["workspaces"].as_array().cloned().unwrap_or_default();
            if rows
                .iter()
                .any(|row| projects.iter().any(|project| has_project(row, project)))
            {
                return Err(refused(400, "`project_ids`: this project has a workspace already"));
            }
            if name.is_empty() {
                return Err(refused(400, "`name` is empty"));
            }
            if let Some(error) = too_long("name", &name) {
                return Err(error);
            }
            let id = format!("w_new{}", changes.next());
            let me = now_link["fingerprint"].clone();
            let repos = projects.iter().enumerate().map(|(at, project)| {
                let name = project_name(read, project).unwrap_or_else(|| "repository".into());
                json!({
                    "id": format!("r_{at}"), "name": name, "kind": "", "first": at == 0, "project_id": project,
                    "path": format!("/Users/dev/src/{name}"), "candidates": [], "here": [me], "can_remove": at > 0,
                })
            });
            let mut made = json!({
                "repos": repos.collect::<Value>(), "branches": [], "agents_paused": null,
                "agent": { "chosen": false, "level": "off", "program": "codex", "label": "Codex", "use": null,
                           "draft": true, "per_hour": 10, "per_day": 40, "state": "off", "hour": 0, "today": 0,
                           "turn": null, "waiting": [] },
                "id": id, "name": name, "project_id": project, "role": team::ADMIN,
                "admin": now_link["fingerprint"], "me": now_link["fingerprint"], "agents_read": true,
                "invite": null, "members": [member_of(&now_link, team::ADMIN, now)],
                "shared": [], "overlaps": [], "drafts": [], "last_seq": 0,
            });
            if knows_guests(&now_link) {
                made["core"] = core::fresh(None);
                changes.core.keep(&id, body);
            }
            changes.made.insert(id.clone(), made);
            Ok(json!({ "workspace": workspace(read, changes, &id, now)? }))
        }
        ["team", "workspaces", id] => {
            let now_workspace = workspace(read, changes, id, now)?;
            if let Some(read) = body.get("agents_read") {
                let Some(read) = read.as_bool() else {
                    return Err(refused(400, "`agents_read` must be true or false"));
                };
                changes.agents_read.insert(id.to_string(), read);
            }
            if let Some(show) = body.get("show_open") {
                if now_workspace["role"] == team::VIEWER {
                    return Err(refused(403, "A viewer cannot do this."));
                }
                let Some(show) = show.as_bool() else {
                    return Err(refused(400, "`show_open` is true or false."));
                };
                changes.show_open.insert(id.to_string(), show);
            }
            if body.get("name").is_some() {
                if now_workspace["role"] != team::ADMIN {
                    return Err(refused(403, "Only the admin of the workspace can do this."));
                }
                let name = text_of("name");
                if name.is_empty() {
                    return Err(refused(400, "Give the workspace a name."));
                }
                changes.names.insert(id.to_string(), name);
            }
            workspace(read, changes, id, now)
        }
        ["team", "workspaces", id, "invite"] => {
            if workspace(read, changes, id, now)?["role"] != team::ADMIN {
                return Err(refused(403, "only the admin invites"));
            }
            let held = workspace(read, changes, id, now)?["invite"].clone();
            let mut invite = match (body["show"] == true, held["open"] == true) {
                (true, true) => held,
                (true, false) => return Err(refused(400, "No invite is open.")),
                _ => {
                    let uses = body["uses"].as_i64().unwrap_or(1);
                    let minutes = body["minutes"].as_i64().unwrap_or(10);
                    let ends = rfc3339(crate::ui::widgets::unix_now() + minutes * 60);
                    json!({
                        "open": true, "expires_at": ends, "uses": uses, "uses_left": uses, "used": 0,
                        "admit": body["admit"],
                    })
                }
            };
            changes.invites.insert(id.to_string(), invite.clone());
            // Made up: no computer answers to it.
            invite["link"] = INVITE_LINK.into();
            invite["code"] = "K7M2QX".into();
            Ok(invite)
        }
        ["team", "workspaces", id, "invite", "close"] => {
            workspace(read, changes, id, now)?;
            changes.invites.insert(id.to_string(), Value::Null);
            ok()
        }
        ["team", "join"] => {
            let (invite, code, name) = (text_of("link"), text_of("code"), text_of("name"));
            let now_link = link(read, changes, now)?;
            if now_link["on"] != true {
                return Err(refused(400, "the team link is off"));
            }
            if invite.strip_prefix("argus-team:").is_none_or(|rest| rest.len() < 16) {
                return Err(refused(400, "`link` is not an invite of Argus"));
            }
            if code.chars().count() != 6 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(refused(400, "`code` has 6 letters and digits"));
            }
            if name.is_empty() {
                return Err(refused(400, "`name` is empty"));
            }
            if let Some(error) = too_long("name", &name) {
                return Err(error);
            }
            let id = format!("g_new{}", changes.next());
            if code == WRONG_CODE {
                let why = "The code is not the one of this invite. 4 tries are left.";
                return Ok(json!({ "join": { "id": id, "state": team::state::FAILED, "why": why } }));
            }
            if knows_guests(&now_link) {
                // One request to a workspace: the newest.
                let same = |one: &&Value| one["host"] == HOST && one["workspace_name"] == HOST_WORKSPACE;
                let before = now_link["joining"].as_array().into_iter().flatten().filter(same);
                let ids: Vec<String> = before.filter_map(|one| Some(one["id"].as_str()?.to_string())).collect();
                changes
                    .asked
                    .retain(|asked| asked.workspace.is_some() || !ids.contains(&asked.id));
                changes.stopped.extend(ids);
            }
            changes.asked.push(Asked {
                id: id.clone(),
                seen: 0,
                admitted: code != REFUSED_CODE,
                silent: code == SILENT_CODE,
                workspace: None,
            });
            Ok(json!({ "join": { "id": id, "state": team::state::WAITING, "why": null } }))
        }
        ["team", "joining", id, "stop"] => {
            changes.asked.retain(|asked| asked.id != *id);
            changes.stopped.insert(id.to_string());
            ok()
        }
        ["team", "workspaces", id, "members", member] => {
            let now_workspace = workspace(read, changes, id, now)?;
            if now_workspace["role"] != team::ADMIN {
                return Err(refused(403, "only the admin changes a role or removes a member"));
            }
            let mut members = now_workspace["members"].as_array().into_iter().flatten();
            let Some(found) = members.find(|m| m["id"] == *member) else {
                return Err(refused(404, "no such member"));
            };
            if found["role"] == team::ADMIN {
                return Err(refused(400, "the admin stays the admin"));
            }
            let key = (id.to_string(), member.to_string());
            match (body["remove"].as_bool(), body["role"].as_str()) {
                (Some(true), _) => {
                    changes.removed.insert(key);
                }
                (_, Some(role @ (team::VIEWER | team::PARTICIPANT))) => {
                    changes.roles.insert(key, role.to_string());
                }
                _ => return Err(refused(400, "`role` must be viewer or participant")),
            }
            workspace(read, changes, id, now)
        }
        ["team", "workspaces", id, "share"] => {
            let now_workspace = workspace(read, changes, id, now)?;
            if !takes_part(&now_workspace) {
                return Err(refused(403, "a viewer cannot share code"));
            }
            let branch = text_of("branch");
            if branch.is_empty() || branch.starts_with('-') {
                return Err(refused(400, "`branch` is not the name of a branch"));
            }
            let mut shared = now_workspace["shared"].as_array().into_iter().flatten();
            if shared.any(|s| s["mine"] == true && s["branch"] == branch.as_str()) {
                return Err(refused(400, "this branch is shared already"));
            }
            let me = myself(&now_workspace);
            let number = changes.next();
            let made = json!({
                "id": format!("s_new{number}"), "member": now_workspace["me"], "member_name": me["name"],
                "mine": true, "branch": branch, "head": format!("{:040x}", 0x5a17_c3e9_u64 + u64::from(number)),
                "files": 3, "shared_at": rfc3339(crate::ui::widgets::unix_now()),
                "fetched": null, "transfer": null, "worktree": null,
            });
            changes.shared.entry(id.to_string()).or_default().push(made.clone());
            Ok(json!({ "shared": made }))
        }
        ["team", "workspaces", id, "channel"] => {
            if !takes_part(&workspace(read, changes, id, now)?) {
                return Err(refused(403, "a viewer reads the channel and does not post"));
            }
            let text = body["text"].as_str().unwrap_or_default().trim();
            match text.chars().count() {
                0 => return Err(refused(400, "`text` is empty")),
                n if n > POST_MAX => {
                    let why = format!("`text` has {n} characters, at most {POST_MAX} are allowed");
                    return Err(refused(400, &why));
                }
                _ => {}
            }
            let post = add_post(read, changes, id, text, None, now)?;
            Ok(json!({ "post": post }))
        }
        ["team", "workspaces", id, "drafts", draft] => {
            let workspace = workspace(read, changes, id, now)?;
            let mut drafts = workspace["drafts"].as_array().into_iter().flatten();
            let found = drafts.find(|d| d["id"] == *draft).cloned();
            let found = found.ok_or_else(|| refused(404, "no such draft"))?;
            match body["do"].as_str() {
                Some("post") => {
                    let (text, agent) = (found["text"].as_str().unwrap_or_default(), found["agent"].as_str());
                    add_post(read, changes, id, text, agent.or(Some("codex")), now)?;
                }
                Some("drop") => {}
                _ => return Err(refused(400, "`do` must be post or drop")),
            }
            changes.drafts.insert(draft.to_string());
            ok()
        }
        [
            "team",
            "workspaces",
            id,
            "shared",
            shared,
            step @ ("fetch" | "open" | "unshare"),
        ] => {
            let workspace = workspace(read, changes, id, now)?;
            let mut branches = workspace["shared"].as_array().into_iter().flatten();
            let found = branches.find(|b| b["id"] == *shared).cloned();
            let found = found.ok_or_else(|| refused(404, "no such shared branch"))?;
            match *step {
                "unshare" if found["mine"] == true => {
                    changes.unshared.insert(shared.to_string());
                    ok()
                }
                "unshare" => Err(refused(403, "only the member who shared a branch can take it back")),
                _ if !takes_part(&workspace) => Err(refused(403, "a viewer cannot fetch code")),
                _ if found["mine"] == true => Err(refused(400, "this branch is your own")),
                "fetch" => {
                    changes.fetched.insert(shared.to_string(), 1);
                    let mut started = found;
                    started["transfer"] = json!({ "state": team::state::FETCHING, "bytes": 0, "why": null });
                    Ok(json!({ "shared": started }))
                }
                _ if found["fetched"].is_null() => Err(refused(400, "fetch the branch first")),
                _ => {
                    // As the engine: a worktree that stands is moved forward, not made anew.
                    let stands = found["worktree"].as_str().filter(|folder| !folder.trim().is_empty());
                    let folder = stands.map(str::to_string).unwrap_or_else(|| {
                        format!(
                            "/Users/dev/.argus/worktrees/shop-mono-team-{}-{}",
                            found["member_name"].as_str().unwrap_or_default().to_lowercase(),
                            shared.trim_start_matches("s_")
                        )
                    });
                    changes.opened.insert(shared.to_string(), folder.clone());
                    Ok(json!({
                        "worktree": folder,
                        "notice": "This worktree has a teammate's code. Running its tests runs that code on this computer.",
                    }))
                }
            }
        }
        ["team", "joins", join] => {
            let link = link(read, changes, now)?;
            let mut joins = link["joins"].as_array().into_iter().flatten();
            if !joins.any(|j| j["id"] == *join) {
                return Err(refused(404, "no such request to join"));
            }
            let Some(admit) = body["admit"].as_bool() else {
                return Err(refused(400, "`admit` must be true or false"));
            };
            if admit {
                let role = match body["role"].as_str() {
                    Some(role @ (team::VIEWER | team::PARTICIPANT)) => role,
                    _ => return Err(refused(400, "`role` must be viewer or participant")),
                };
                let mut joins = link["joins"].as_array().into_iter().flatten();
                let asked = joins.find(|j| j["id"] == *join).cloned().unwrap_or_default();
                let workspace = asked["workspace"].as_str().unwrap_or_default().to_string();
                let member = json!({
                    "id": asked["fingerprint"], "name": asked["name"], "role": role, "me": false,
                    "state": team::presence::ONLINE, "last_seen": rfc3339(now), "worktrees": [], "running": [],
                });
                changes.admitted.entry(workspace).or_default().push(member);
            }
            changes.joins.insert(join.to_string());
            ok()
        }
        ["team", "workspaces", id, "leave"] => {
            workspace(read, changes, id, now)?;
            changes.left.insert(id.to_string());
            ok()
        }
        _ => Err(refused(400, "sample data cannot be changed")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::api::models::from_value;
    use crate::api::team::{
        Channel, Invite, JoinAnswer, LinkPatch, Opened, Overlaps, PostAnswer, SharedAnswer, TeamLink, Workspace,
        WorkspaceAnswer, admit_body, agents_read_body, channel_after_path, channel_path, close_invite_path, draft_body,
        draft_path, fetch_path, invite_path, join_body, join_request_path, leave_path, member_path, new_workspace_body,
        nothing, open_path, overlap_path, refuse_body, remove_body, rename_body, role_body, say_body, share_body,
        share_path, stop_joining_path, unshare_path, workspace_path,
    };
    use crate::api::workspace::{
        Of, Whose, add_repo_body, branch_path, copy, core_body, core_path, core_stop_body, core_stop_path, repo_body,
        repo_path, repos_path,
    };
    use crate::ui::team::branches::words as branch_words;
    use crate::ui::team::{core_cards, core_words, link_words, words};

    const WS: &str = "w_cart";
    /// A moment the samples stand for: 2026-12-31, 08:00 UTC, before the hour of their `now`.
    const NOW: i64 = 1_798_704_000;

    fn folder(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(name)
    }

    /// Reads from a folder of a state, and from the default folder what it does not have.
    fn reader(name: &'static str) -> impl Fn(&str) -> Result<Value, ApiError> {
        move |file: &str| {
            let bytes = std::fs::read(folder(name).join(file))
                .or_else(|_| std::fs::read(folder("projects").join(file)))
                .map_err(|_| refused(404, "no fixture"))?;
            serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
        }
    }

    fn segments(path: &str) -> (Vec<&str>, &str) {
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        (route.split('/').collect(), query)
    }

    fn get<T: serde::de::DeserializeOwned + Default>(state: &'static str, changes: &mut Changes, path: &str) -> T {
        let (segments, query) = segments(path);
        from_value(&answer(&reader(state), changes, &segments, query, NOW).unwrap())
    }

    fn post(state: &'static str, changes: &mut Changes, path: &str, body: &Value) -> Result<Value, ApiError> {
        let (segments, _) = segments(path);
        change(&reader(state), changes, &segments, body, NOW)
    }

    const STATES: [&str; 25] = [
        "projects",
        "team-admin",
        "team-members",
        "team-viewer",
        "team-removed",
        "team-closed",
        "team-error",
        "team-new",
        "team-joining",
        "team-two",
        "workspace-full",
        "workspace-small",
        "workspace-alone",
        "workspace-joined",
        "workspace-viewer",
        "workspace-conflict",
        "there-new",
        "there-works",
        "there-closed",
        "there-ways",
        "core-asked",
        "core-works",
        "link-moved",
        "link-lost",
        "link-silent",
    ];

    #[test]
    fn every_sample_of_the_team_is_read_and_fits_together() {
        for state in STATES {
            let changes = &mut Changes::new();
            let link: TeamLink = get(state, changes, team::TEAM);
            assert_eq!(link.fingerprint.len(), 64, "{state}");
            assert!(link.on && link.port == 8788, "{state}");
            assert!(!link.addresses.is_empty() && !link.device_name.is_empty(), "{state}");
            for row in &link.workspaces {
                let workspace: Workspace = get(state, changes, &workspace_path(&row.id));
                assert_eq!((&workspace.id, &workspace.name), (&row.id, &row.name), "{state}");
                assert_eq!(workspace.project_id, row.project_id, "{state}");
                assert_eq!(workspace.role, row.role, "{state}");
                assert_eq!(workspace.me, link.fingerprint, "{state}");
                let stay = workspace.members.iter().filter(|m| !m.left).count();
                assert_eq!(stay as i64, row.members, "{state}");
                assert_eq!(workspace.online(link.listening) as i64, row.online, "{state}");
                assert_eq!(workspace.removed, row.removed, "{state}");
                assert_eq!(workspace.last_seq, row.last_seq, "{state}");
                let me: Vec<_> = workspace.members.iter().filter(|m| m.me).collect();
                assert_eq!(me.len(), 1, "{state}");
                assert_eq!((&me[0].id, &me[0].role), (&workspace.me, &workspace.role), "{state}");
                let admins = workspace.members.iter().filter(|m| m.role == team::ADMIN);
                assert_eq!(admins.map(|m| &m.id).collect::<Vec<_>>(), [&workspace.admin], "{state}");
                for member in &workspace.members {
                    assert_eq!(member.id.len(), 64, "{state}");
                    assert!(member.last_seen.as_deref().and_then(unix_of).is_some(), "{state}");
                    for worktree in &member.worktrees {
                        assert_eq!(worktree.head.len(), 40, "{state}");
                        assert_eq!(worktree.dirty, !worktree.changed_files.is_empty(), "{state}");
                        let relative = worktree.changed_files.iter().all(|f| !f.starts_with('/'));
                        assert!(relative && !worktree.name.contains('/'), "no absolute paths: {state}");
                    }
                }
                for shared in &workspace.shared {
                    let owner = workspace.members.iter().find(|m| m.id == shared.member);
                    let owner = owner.unwrap_or_else(|| panic!("{state}: {} has no owner", shared.id));
                    assert_eq!((&owner.name, owner.me), (&shared.member_name, shared.mine), "{state}");
                    assert_ne!(owner.role, team::VIEWER, "a viewer shares nothing: {state}");
                    assert!(
                        unix_of(&shared.shared_at).is_some() && shared.head.len() == 40,
                        "{state}"
                    );
                    if shared.worktree.is_some() {
                        assert!(shared.fetched.is_some(), "opened before it was fetched: {state}");
                    }
                    if !workspace.takes_part() || shared.mine {
                        let untouched = shared.fetched.is_none() && shared.transfer.is_none();
                        assert!(untouched, "{state}: {} cannot be here", shared.id);
                    }
                }
                for overlap in &workspace.overlaps {
                    let mine = workspace.members.iter().find(|m| m.me).unwrap();
                    let changed =
                        |m: &team::Member| m.worktrees.iter().any(|w| w.changed_files.contains(&overlap.path));
                    assert!(changed(mine), "{state}: {}", overlap.path);
                    for other in &overlap.members {
                        let other = workspace.members.iter().find(|m| m.id == other.id).unwrap();
                        assert!(!other.me && changed(other), "{state}: {}", overlap.path);
                    }
                }
                let channel: Channel = get(state, changes, &channel_after_path(&row.id, 0));
                assert_eq!(channel.last_seq, row.last_seq, "{state}");
                assert_eq!(channel.posts.len() as i64, row.last_seq, "{state}");
                for (at, post) in channel.posts.iter().enumerate() {
                    assert_eq!(post.seq, at as i64 + 1, "{state}");
                    assert!(unix_of(&post.at).is_some(), "{state}");
                    assert_eq!(post.author.me, post.author.member == workspace.me, "{state}");
                    let known = workspace.members.iter().any(|m| m.id == post.author.member);
                    assert!(known, "{state}: post {} is by nobody", post.seq);
                    assert!(words::line_of(post).is_some() != words::is_words(post), "{state}");
                }
                let times: Vec<i64> = channel.posts.iter().filter_map(|p| unix_of(&p.at)).collect();
                assert!(times.is_sorted(), "{state}");
            }
        }
    }

    #[test]
    fn the_default_samples_have_every_state_of_the_page() {
        let changes = &mut Changes::new();
        let link: TeamLink = get("projects", changes, team::TEAM);
        assert!(link.listening && link.error.is_none() && link.joins.is_empty());
        assert_eq!(
            link.workspaces.len(),
            1,
            "one project has a workspace, the others have none"
        );
        let workspace: Workspace = get("projects", changes, &workspace_path(WS));
        assert_eq!(workspace.role, team::PARTICIPANT);
        let seen: Vec<(&str, &str, &str)> = workspace
            .members
            .iter()
            .map(|m| (m.name.as_str(), m.role.as_str(), m.state.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("Bat", "admin", "online"),
                ("Saraa", "participant", "online"),
                ("Tomo", "viewer", "away")
            ]
        );
        let bat = &workspace.members[0];
        assert_eq!(words::running(&bat.running[0]), "Codex · issue 12 · task 2 of 5");
        let states: Vec<words::Branch> = workspace.shared.iter().map(words::branch_state).collect();
        assert!(matches!(states[0], words::Branch::Opened(_)));
        assert_eq!(states[1], words::Branch::Offered);
        assert!(matches!(states[2], words::Branch::Failed(_)));
        assert_eq!(states[3], words::Branch::Mine);
        assert_eq!((workspace.overlaps.len(), workspace.drafts.len()), (1, 1));
        let channel: Channel = get("projects", changes, &channel_path(WS));
        let kinds: BTreeSet<(&str, &str)> = channel
            .posts
            .iter()
            .map(|p| (p.author.kind.as_str(), p.kind.as_str()))
            .collect();
        for wanted in [
            ("person", "say"),
            ("agent", "note"),
            ("argus", "started"),
            ("argus", "done"),
            ("argus", "shared"),
            ("argus", "joined"),
        ] {
            assert!(kinds.contains(&wanted), "{wanted:?}");
        }
        assert!(channel.posts.iter().any(|p| p.author.me) && channel.posts.iter().any(|p| !p.author.me));
        // The admin's computer: someone asks to join, a branch is on its way, one is here.
        let admin: TeamLink = get("team-admin", changes, team::TEAM);
        assert_eq!(admin.joins.len(), 1);
        assert_eq!(admin.joins[0].fingerprint.len(), 64);
        let workspace: Workspace = get("team-admin", changes, &workspace_path(WS));
        assert!(workspace.is_admin() && workspace.invite.as_ref().is_some_and(|i| i.open));
        let states: Vec<words::Branch> = workspace.shared.iter().map(words::branch_state).collect();
        assert_eq!(states[0], words::Branch::Fetching(348_160));
        assert_eq!(states[1], words::Branch::Fetched);
        // The other states.
        let off: TeamLink = from_value(&answer(&reader("team-off"), changes, &["team"], "", NOW).unwrap());
        assert!(!off.on && !off.listening && off.workspaces.is_empty());
        let down: TeamLink = get("team-error", changes, team::TEAM);
        assert!(down.on && !down.listening && down.error.is_some());
        let joining: TeamLink = get("team-joining", changes, team::TEAM);
        let states: Vec<(&str, Option<bool>)> = joining.joining.iter().map(|j| (j.state.as_str(), j.reached)).collect();
        assert_eq!(
            states,
            [
                ("waiting", Some(true)),
                ("waiting", Some(false)),
                ("refused", Some(true)),
                ("failed", Some(false))
            ]
        );
        assert!(joining.joining.iter().all(|j| j.project_id.is_some()));
        // Two workspaces, and somebody asks to be let into the one listed after the other.
        let two: TeamLink = get("team-two", changes, team::TEAM);
        let names: Vec<(&str, &str)> = two
            .workspaces
            .iter()
            .map(|row| (row.name.as_str(), row.role.as_str()))
            .collect();
        assert_eq!(names, [("cart-demo", team::PARTICIPANT), ("pay-demo", team::ADMIN)]);
        assert_eq!(two.joins[0].workspace, two.workspaces[1].id);
        let older = answer(&reader("team-older-engine"), changes, &["team"], "", NOW).unwrap_err();
        assert!(older.is_missing_endpoint());
        let viewer: Workspace = get("team-viewer", changes, &workspace_path(WS));
        assert!(!viewer.takes_part());
    }

    #[test]
    fn the_times_are_moved_by_whole_days() {
        let changes = &mut Changes::new();
        let channel: Channel = get("projects", changes, &channel_path(WS));
        let (first, last) = (channel.posts.first().unwrap(), channel.posts.last().unwrap());
        // Written down on 2026-12-29 at 10:45; shown on 2026-12-31 at 08:00: one day later, so
        // that nothing is of a moment that has not come.
        assert_eq!(first.at, "2026-12-29T15:02:10Z");
        assert_eq!(last.at, "2026-12-30T10:42:30Z");
        assert!(unix_of(&last.at).unwrap() <= NOW);
        let workspace: Workspace = get("projects", changes, &workspace_path(WS));
        assert_eq!(workspace.shared[0].shared_at, "2026-12-30T09:30:20Z");
        assert_eq!(workspace.members[0].last_seen.as_deref(), Some("2026-12-30T10:44:50Z"));
    }

    #[test]
    fn the_channel_is_asked_for_in_parts() {
        let changes = &mut Changes::new();
        let all: Channel = get("projects", changes, &channel_path(WS));
        let tail: Channel = get("projects", changes, &channel_after_path(WS, 12));
        assert_eq!(tail.last_seq, all.last_seq);
        assert_eq!(tail.posts.iter().map(|p| p.seq).collect::<Vec<_>>(), [13, 14, 15]);
        let none: Channel = get("projects", changes, &channel_after_path(WS, all.last_seq));
        assert!(none.posts.is_empty() && none.last_seq == all.last_seq);
        let two: Channel = get("projects", changes, &format!("{}?after=0&limit=2", channel_path(WS)));
        assert_eq!(two.posts.len(), 2);
        let unknown = answer(&reader("projects"), changes, &["team", "workspaces", "w_x"], "", NOW);
        assert!(matches!(unknown, Err(ApiError::Status { status: 404, .. })));
        let odd = answer(&reader("projects"), changes, &["team", "later"], "", NOW).unwrap_err();
        assert!(odd.is_missing_endpoint());
    }

    #[test]
    fn a_post_and_a_draft_go_into_the_channel() {
        let changes = &mut Changes::new();
        let said = post("projects", changes, &channel_path(WS), &say_body("  On it.  ")).unwrap();
        let said: PostAnswer = from_value(&said);
        assert_eq!((said.post.seq, said.post.text.as_str()), (16, "On it."));
        assert!(said.post.author.me && said.post.author.name == "Saraa" && said.post.kind == "say");
        let link: TeamLink = get("projects", changes, team::TEAM);
        assert_eq!(link.workspaces[0].last_seq, 16);
        for (body, why) in [(say_body(" "), "empty"), (say_body(&"a".repeat(4_001)), "4001")] {
            let error = post("projects", changes, &channel_path(WS), &body).unwrap_err();
            assert!(error.to_string().contains(why), "{error}");
        }
        // The draft of the agent: posted as it is, as a note of the agent.
        let draft = draft_path(WS, "d_1");
        let before: Workspace = get("projects", changes, &workspace_path(WS));
        post("projects", changes, &draft, &draft_body(true)).unwrap();
        let after: Workspace = get("projects", changes, &workspace_path(WS));
        assert!(after.drafts.is_empty() && after.last_seq == 17);
        let news: Channel = get("projects", changes, &channel_after_path(WS, 15));
        assert_eq!(news.posts.len(), 2);
        let note = &news.posts[1];
        assert_eq!((note.kind.as_str(), note.author.kind.as_str()), ("note", "agent"));
        assert_eq!(note.text, before.drafts[0].text);
        assert!(
            post("projects", changes, &draft, &draft_body(false)).is_err(),
            "it is gone"
        );
        // Dropped: nothing is said.
        let changes = &mut Changes::new();
        post("projects", changes, &draft, &draft_body(false)).unwrap();
        let after: Workspace = get("projects", changes, &workspace_path(WS));
        assert!(after.drafts.is_empty() && after.last_seq == 15);
        // A viewer does not post.
        let refused = post("team-viewer", changes, &channel_path(WS), &say_body("Hello")).unwrap_err();
        assert!(matches!(refused, ApiError::Status { status: 403, .. }));
    }

    #[test]
    fn a_shared_branch_is_fetched_opened_and_taken_back() {
        let changes = &mut Changes::new();
        let started = post("projects", changes, &fetch_path(WS, "s_2"), &nothing()).unwrap();
        let started: SharedAnswer = from_value(&started);
        assert_eq!(words::branch_state(&started.shared), words::Branch::Fetching(0));
        let mut seen = Vec::new();
        for _ in 0..5 {
            let workspace: Workspace = get("projects", changes, &workspace_path(WS));
            seen.push(words::branch_state(&workspace.shared[1]));
        }
        assert_eq!(seen[0], words::Branch::Fetching(412_000));
        assert_eq!(seen[2], words::Branch::Fetching(1_236_000));
        assert_eq!(seen[3], words::Branch::Fetched);
        assert_eq!(seen[4], words::Branch::Fetched);
        let opened = post("projects", changes, &open_path(WS, "s_2"), &nothing()).unwrap();
        let opened: Opened = from_value(&opened);
        assert!(opened.worktree.starts_with('/') && opened.notice.contains("teammate's code"));
        let workspace: Workspace = get("projects", changes, &workspace_path(WS));
        assert_eq!(
            words::branch_state(&workspace.shared[1]),
            words::Branch::Opened("shop-mono-team-bat-2".into())
        );
        // Opened once more, as after a later fetch: the same worktree, moved forward.
        let again: Opened = from_value(&post("projects", changes, &open_path(WS, "s_1"), &nothing()).unwrap());
        assert!(again.worktree.ends_with("/shop-mono-team-bat-12"), "{}", again.worktree);
        // In the sample of the closed workspace that branch was shared again after more commits.
        let closed: Workspace = get("team-closed", &mut Changes::new(), &workspace_path(WS));
        assert_eq!(words::branch_state(&closed.shared[0]), words::Branch::Newer);
        assert!(words::fetch_leaves_behind(&closed.shared[0]));
        // What is not here cannot be opened; one's own branch is not fetched.
        assert!(post("projects", changes, &open_path(WS, "s_3"), &nothing()).is_err());
        assert!(post("projects", changes, &fetch_path(WS, "s_4"), &nothing()).is_err());
        assert!(post("projects", changes, &unshare_path(WS, "s_1"), &nothing()).is_err());
        post("projects", changes, &unshare_path(WS, "s_4"), &nothing()).unwrap();
        let workspace: Workspace = get("projects", changes, &workspace_path(WS));
        assert!(workspace.shared.iter().all(|s| s.id != "s_4"));
        let viewer = post("team-viewer", changes, &fetch_path(WS, "s_2"), &nothing()).unwrap_err();
        assert!(matches!(viewer, ApiError::Status { status: 403, .. }));
    }

    #[test]
    fn a_request_to_join_is_answered_and_a_workspace_is_left() {
        let changes = &mut Changes::new();
        let request = join_request_path("j_1");
        assert!(post("team-admin", changes, &request, &json!({})).is_err());
        post("team-admin", changes, &request, &refuse_body()).unwrap();
        let link: TeamLink = get("team-admin", changes, team::TEAM);
        assert!(link.joins.is_empty());
        assert!(
            post("team-admin", changes, &request, &refuse_body()).is_err(),
            "it is answered"
        );
        let overlaps: Overlaps = get("team-admin", changes, &overlap_path(WS, "iss12"));
        assert_eq!(overlaps.overlaps.len(), 1);
        post("team-admin", changes, &leave_path(WS), &nothing()).unwrap();
        let link: TeamLink = get("team-admin", changes, team::TEAM);
        assert!(link.workspaces.is_empty());
        let path = workspace_path(WS);
        let (segments, query) = segments(&path);
        assert!(answer(&reader("team-admin"), changes, &segments, query, NOW).is_err());
        // What the samples do not know is refused.
        let refused = post("projects", changes, "team/later", &json!({})).unwrap_err();
        assert_eq!(refused.to_string(), "sample data cannot be changed");
    }

    #[test]
    fn the_overlap_is_the_one_of_the_issue_asked_about() {
        let changes = &mut Changes::new();
        // Issue 7 of the sample project works in `shop-mono-7`, where one file is changed twice.
        let seven: Overlaps = get("projects", changes, &overlap_path(WS, "iss07shop"));
        assert_eq!(seven.overlaps.len(), 1);
        assert_eq!(seven.overlaps[0].members[0].name, "Bat");
        let eight: Overlaps = get("projects", changes, &overlap_path(WS, "iss08shop"));
        assert!(eight.overlaps.is_empty());
        let unnamed: Overlaps = get("projects", changes, &overlap_path(WS, ""));
        assert!(unnamed.overlaps.is_empty());
    }

    fn error_of(answer: Result<Value, ApiError>) -> String {
        answer.unwrap_err().to_string()
    }

    #[test]
    fn the_link_is_set_one_thing_at_a_time_and_refuses_what_cannot_be() {
        let changes = &mut Changes::new();
        // Off and without an address: it cannot be turned on.
        let off: TeamLink = get("team-off", changes, team::TEAM);
        assert!(!off.on && off.address.is_none() && off.addresses.len() == 2);
        let on = LinkPatch::switch(true).body();
        assert_eq!(
            error_of(post("team-off", changes, team::TEAM, &on)),
            "`address` is not set: choose the address the link listens on"
        );
        let patch = |patch: LinkPatch| patch.body();
        let address = |ip: &str| {
            patch(LinkPatch {
                address: Some(ip.into()),
                ..Default::default()
            })
        };
        assert_eq!(
            error_of(post("team-off", changes, team::TEAM, &address("10.9.9.9"))),
            "`address` is not an address of this computer"
        );
        let chosen: TeamLink = from_value(&post("team-off", changes, team::TEAM, &address("192.168.1.24")).unwrap());
        assert_eq!(chosen.address.as_deref(), Some("192.168.1.24"));
        assert!(!chosen.on && !chosen.listening);
        let turned: TeamLink = from_value(&post("team-off", changes, team::TEAM, &on).unwrap());
        assert!(turned.on && turned.listening);
        // The port and the name.
        for port in [
            json!({ "port": 80 }),
            json!({ "port": 70000 }),
            json!({ "port": "8788" }),
        ] {
            assert_eq!(
                error_of(post("team-off", changes, team::TEAM, &port)),
                "`port` must be a number from 1024 to 65535"
            );
        }
        let named = patch(LinkPatch {
            port: Some(9000),
            device_name: Some("Mac of Saraa, the small one".into()),
            ..Default::default()
        });
        post("team-off", changes, team::TEAM, &named).unwrap();
        let link: TeamLink = get("team-off", changes, team::TEAM);
        assert_eq!(
            (link.port, link.device_name.as_str()),
            (9000, "Mac of Saraa, the small one")
        );
        assert!(
            error_of(post("team-off", changes, team::TEAM, &json!({ "device_name": " " })))
                .starts_with("`device_name`")
        );
        // Another port ends what the port before could not do.
        let stuck: TeamLink = get("team-error", &mut Changes::new(), team::TEAM);
        assert!(stuck.on && !stuck.listening && stuck.error.is_some());
        let changes = &mut Changes::new();
        let moved: TeamLink = from_value(&post("team-error", changes, team::TEAM, &json!({ "port": 8790 })).unwrap());
        assert!(moved.listening && moved.error.is_none() && moved.port == 8790);
    }

    #[test]
    fn a_new_identity_leaves_every_workspace() {
        let changes = &mut Changes::new();
        let before: TeamLink = get("team-admin", changes, team::TEAM);
        assert!(!before.workspaces.is_empty() && !before.joins.is_empty());
        let after: TeamLink = from_value(&post("team-admin", changes, team::RESET_IDENTITY, &nothing()).unwrap());
        assert_ne!(after.fingerprint, before.fingerprint);
        assert_eq!(after.fingerprint.len(), 64);
        assert!(after.fingerprint.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(after.workspaces.is_empty() && after.joins.is_empty() && after.joining.is_empty());
        let path = workspace_path(WS);
        let (segments, query) = segments(&path);
        assert!(answer(&reader("team-admin"), changes, &segments, query, NOW).is_err());
        // Each one is another.
        let again: TeamLink = from_value(&post("team-admin", changes, team::RESET_IDENTITY, &nothing()).unwrap());
        assert_ne!(again.fingerprint, after.fingerprint);
    }

    // ---- agents that work where the code is

    fn shop(state: &'static str, changes: &mut Changes) -> Workspace {
        get(state, changes, &workspace_path("w_shop"))
    }

    #[test]
    fn who_joined_reads_where_the_code_is() {
        let changes = &mut Changes::new();
        let link: TeamLink = get("there-new", changes, team::TEAM);
        assert!(link.knows_guests());
        let shop = shop("there-new", changes);
        assert!(
            shop.core.is_none(),
            "nothing is on this computer: there is nothing to decide"
        );
        let places: Vec<String> = shop
            .repos
            .iter()
            .filter_map(|repo| Some(core_words::place(repo.elsewhere.as_ref()?, true)))
            .collect();
        assert_eq!(places, ["On Bat's computer. Your agent works there."; 2]);
        assert_eq!(
            core_words::what_is_there(&shop),
            ["web and api are on Bat's computer. The code stays there, and your agent works there."]
        );
    }

    #[test]
    fn a_member_sees_what_the_agents_change_at_another_computer() {
        let changes = &mut Changes::new();
        let shop = shop("there-works", changes);
        let branch = &shop.branches[0];
        let people = branch_words::people(&shop, branch, &Of::Together);
        let names: Vec<(&str, i64, bool)> = people
            .iter()
            .map(|one| (one.name.as_str(), one.files, one.works))
            .collect();
        assert_eq!(
            names,
            [
                ("Together", 0, false),
                ("Saraa's agent, on Bat's computer", 2, true),
                ("Your agent, on Bat's computer", 1, true),
            ],
            "nobody makes a copy of code that is not here"
        );
        // The first question goes to the computer of Bat, the next one has the files.
        let of = Of::GuestOf(shop.members[1].id.clone());
        let asked = branch_words::asked(&shop, branch, &of);
        assert_eq!(asked.len(), 1);
        let path = format!(
            "{}/diff?repo={}&branch={}&of={}",
            workspace_path(&shop.id),
            asked[0].repo,
            branch.id,
            of.key()
        );
        let split = segments;
        let (segments, query) = split(&path);
        let mut ask = || answer(&reader("there-works"), changes, &segments, query, NOW).unwrap();
        assert_eq!(ask()["state"], "asking");
        assert_eq!(ask()["review"]["files"][0]["path"], "src/Login.tsx");
        // What was sent is asked for in the same way: "Show changes" leads there.
        let of = branch_words::changed_by(&shop, branch, &shop.me, true);
        assert_eq!(of, Of::Together);
        let asked = branch_words::asked(&shop, branch, &of);
        assert_eq!(asked.len(), 2);
        let path = format!(
            "{}/diff?repo={}&branch={}&of={}",
            workspace_path(&shop.id),
            asked[0].repo,
            branch.id,
            of.key()
        );
        let (segments, query) = split(&path);
        let sent = answer(&reader("there-works"), changes, &segments, query, NOW).unwrap();
        assert_eq!(sent["review"]["files"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn the_samples_have_a_repository_in_each_place() {
        let shop = shop("there-ways", &mut Changes::new());
        let place = |repo: &crate::api::workspace::Repo| {
            let there = repo.elsewhere.as_ref()?;
            Some(core_words::place(there, true))
        };
        let places: Vec<Option<String>> = shop.repos.iter().map(place).collect();
        assert_eq!(
            places,
            [
                Some("On Bat's computer. Your agent works there.".into()),
                None,
                Some("On Saraa's computer. Saraa has to allow your agent first.".into()),
                Some("Anu's computer is not online. Your agent can work there when it is back.".into()),
                Some("Anu needs Argus 0.9.1. Then your agent can work on Anu's computer.".into()),
                None,
            ]
        );
    }

    #[test]
    fn the_maker_is_asked_once_and_the_answer_holds_for_the_workspace() {
        let changes = &mut Changes::new();
        let link: TeamLink = get("core-asked", changes, team::TEAM);
        let needs = |link: &TeamLink| link.workspaces.iter().map(|row| row.needs).collect::<Vec<_>>();
        assert_eq!(needs(&link), [1, 1]);
        let first = shop("core-asked", changes);
        let asking = core_cards::asking(&first).expect("Tomo's agent waits");
        assert_eq!(
            core_words::wants(&asking.asks, None).as_deref(),
            Some("Tomo's agent wants to work on this computer")
        );
        post("core-asked", changes, &core_path(&first.id), &core_body(true)).unwrap();
        let first = shop("core-asked", changes);
        assert!(core_cards::asking(&first).is_none());
        assert_eq!(first.core.as_ref().and_then(|core| core.open), Some(true));
        // The other workspace asks for itself, and "Not now" is an answer too.
        let second: Workspace = get("core-asked", changes, &workspace_path(WS));
        assert_eq!(core_cards::asking(&second).map(|asking| asking.asks.len()), Some(2));
        post("core-asked", changes, &core_path(WS), &core_body(false)).unwrap();
        let link: TeamLink = get("core-asked", changes, team::TEAM);
        assert_eq!(needs(&link), [0, 0]);
    }

    #[test]
    fn an_agent_that_works_here_is_stopped_and_leaves_its_folder() {
        let changes = &mut Changes::new();
        let before = shop("core-works", changes);
        let works = before.core.clone().unwrap_or_default().works;
        let lines: Vec<String> = works.iter().map(|work| core_words::works_here(work, &before)).collect();
        assert_eq!(
            lines,
            [
                "Tomo's agent works here in #fix-login, 1 file",
                "Saraa's agent reads api here"
            ]
        );
        let stop = core_stop_path(&before.id);
        post("core-works", changes, &stop, &core_stop_body(&works[0].id)).unwrap();
        let after = shop("core-works", changes);
        assert_eq!(after.core.as_ref().map(|core| core.works.len()), Some(1));
        let folder = &after.branches[0].repos[0].guests[0];
        assert_eq!((folder.state.as_str(), folder.files), (copy::CHANGED, 1));
        assert!(error_of(post("core-works", changes, &stop, &core_stop_body(&works[0].id))).contains("any more"));
        // What it left is sent by the person, and then its folder can go.
        let (repo, tomo) = (
            after.branches[0].repos[0].repo.clone(),
            Whose::Guest(folder.member.clone()),
        );
        let act = |what: &str| format!("{}/{what}", branch_path(&after.id, &after.branches[0].id));
        let body = repo_body(&repo, &tomo);
        assert!(error_of(post("core-works", changes, &act("remove_copy"), &body)).contains("not sent"));
        post("core-works", changes, &act("send"), &body).unwrap();
        post("core-works", changes, &act("remove_copy"), &body).unwrap();
        assert!(shop("core-works", changes).branches[0].repos[0].guests.is_empty());
    }

    #[test]
    fn turning_it_off_stops_who_works_here() {
        let changes = &mut Changes::new();
        let id = shop("core-works", changes).id;
        post("core-works", changes, &core_path(&id), &core_body(false)).unwrap();
        let core = shop("core-works", changes).core.unwrap_or_default();
        assert_eq!((core.open, core.works.len()), (Some(false), 0));
    }

    #[test]
    fn who_makes_a_workspace_or_connects_a_folder_decides_for_this_computer() {
        let made = |open: bool| {
            let changes = &mut Changes::new();
            let body = new_workspace_body("docs", "Bat", &["c3d4e5f60718293a".into()], Some(open));
            let made: WorkspaceAnswer = from_value(&post("there-new", changes, team::WORKSPACES, &body).unwrap());
            made.workspace.core.and_then(|core| core.open)
        };
        assert_eq!((made(true), made(false)), (Some(true), Some(false)));
        // An engine that does not know it says nothing of it.
        let changes = &mut Changes::new();
        let body = new_workspace_body("docs", "Bat", &["c3d4e5f60718293a".into()], None);
        let old: WorkspaceAnswer = from_value(&post("workspace-joined", changes, team::WORKSPACES, &body).unwrap());
        assert!(old.workspace.core.is_none());
        // Adding a repository says it too, and one that is only connected leaves it open.
        let changes = &mut Changes::new();
        let open = |changes: &mut Changes| shop("there-new", changes).core.map(|core| core.open);
        assert_eq!(open(changes), None);
        let web = shop("there-new", changes).repos[0].id.clone();
        let here = json!({ "project_id": "0718293a4b5c6d7e" });
        post("there-new", changes, &repo_path("w_shop", &web), &here).unwrap();
        assert_eq!(open(changes), Some(None));
        assert!(shop("there-new", changes).repos[0].elsewhere.is_none());
        let add = add_repo_body("c3d4e5f60718293a", None, Some(true));
        post("there-new", changes, &repos_path("w_shop"), &add).unwrap();
        assert_eq!(open(changes), Some(Some(true)));
    }

    // ---- computers that do not find each other

    #[test]
    fn in_another_network_the_link_goes_on_at_the_address_that_is_chosen() {
        let changes = &mut Changes::new();
        let link: TeamLink = get("link-moved", changes, team::TEAM);
        assert!(!link.listening && link.error.is_some());
        let link_words::Way { ip, label, .. } = link_words::moved_to(&link).remove(0);
        assert_eq!((ip.as_str(), label.as_str()), ("10.0.0.5", "Use 10.0.0.5 (Wi-Fi)"));
        let patch = LinkPatch {
            address: Some(ip),
            ..Default::default()
        };
        let link: TeamLink = from_value(&post("link-moved", changes, team::TEAM, &patch.body()).unwrap());
        assert!(link.listening && link.error.is_none() && link_words::moved_to(&link).is_empty());
        assert_eq!(link.address.as_deref(), Some("10.0.0.5"));
    }

    #[test]
    fn a_workspace_where_nobody_is_says_what_helps_to_a_member_and_to_the_admin() {
        let changes = &mut Changes::new();
        let shop: Workspace = get("link-lost", changes, &workspace_path("w_shop"));
        let lost = link_words::lost(&shop).unwrap();
        assert!(
            lost.line
                .contains("Argus looks for Saraa at 192.168.1.24 and Tomo at 192.168.1.31.")
        );
        assert!(!lost.admin && lost.help.starts_with("192.168.1.24 does not answer."));
        let mine: Workspace = get("link-lost", changes, &workspace_path(WS));
        assert!(link_words::lost(&mine).unwrap().admin);
    }

    #[test]
    fn a_request_nobody_answers_says_why_and_can_be_stopped() {
        let changes = &mut Changes::new();
        let listed = |changes: &mut Changes| -> Vec<(String, String)> {
            let link: TeamLink = get("link-silent", changes, team::TEAM);
            let rows = words::asked_to_join(&link.joining, &BTreeMap::new(), NOW);
            let row = |one: &&team::Joining| (words::joining_name(one).to_string(), link_words::in_short(one));
            rows.iter().map(row).collect()
        };
        let row = |name: &str, says: &str| (name.to_string(), says.to_string());
        assert_eq!(
            listed(changes),
            [
                row("docs", "The admin refused."),
                row("pay-demo", "The admin has not let you in yet."),
                row("cart-demo", "192.168.1.20 does not answer."),
            ]
        );
        post("link-silent", changes, &stop_joining_path("g_7"), &nothing()).unwrap();
        assert_eq!(listed(changes).len(), 2);
        // However often it is tried again, it is one row.
        for _ in 0..3 {
            let body = join_body(INVITE_LINK, SILENT_CODE, "Bat");
            post("link-silent", changes, team::JOIN, &body).unwrap();
            listed(changes);
        }
        assert_eq!(
            listed(changes)[2..],
            [row("cart-demo", "192.168.1.20 does not answer.")]
        );
        let link: TeamLink = get("link-silent", changes, team::TEAM);
        let last = link.joining.last().unwrap();
        assert!(last.can_stop && last.hint.as_deref().is_some_and(|hint| hint.contains("Click Allow.")));
        // Nobody let this computer in, however long it waits.
        for _ in 0..8 {
            listed(changes);
        }
        let link: TeamLink = get("link-silent", changes, team::TEAM);
        assert!(link.workspaces.is_empty() && link.joining.last().unwrap().can_stop);
        // An engine that does not know why: as it was.
        let old = &mut Changes::new();
        post("team-new", old, team::JOIN, &join_body(INVITE_LINK, "123456", "Bat")).unwrap();
        let link: TeamLink = get("team-new", old, team::TEAM);
        assert!(!link.joining[0].can_stop && link.joining[0].hint.is_none() && !link.knows_guests());
    }

    const OTHER_PROJECT: &str = "a1b2c3d4e5f60718";

    #[test]
    fn a_workspace_is_made_for_a_project_that_has_none() {
        let changes = &mut Changes::new();
        let body = |project: &str, name: &str| new_workspace_body(name, "Saraa", &[project.to_string()], None);
        assert_eq!(
            error_of(post(
                "projects",
                changes,
                team::WORKSPACES,
                &body("0718293a4b5c6d7e", "again")
            )),
            "`project_ids`: this project has a workspace already"
        );
        assert_eq!(
            error_of(post("projects", changes, team::WORKSPACES, &body(OTHER_PROJECT, " "))),
            "`name` is empty"
        );
        assert!(error_of(post("projects", changes, team::WORKSPACES, &json!({}))).starts_with("`project_ids`"));
        let made: WorkspaceAnswer = from_value(
            &post(
                "projects",
                changes,
                team::WORKSPACES,
                &body(OTHER_PROJECT, "argus-demo"),
            )
            .unwrap(),
        );
        let made = made.workspace;
        assert_eq!((made.name.as_str(), made.role.as_str()), ("argus-demo", team::ADMIN));
        assert_eq!(made.project_id, OTHER_PROJECT);
        assert_eq!(made.members.len(), 1);
        assert!(made.members[0].me && made.admin == made.me);
        let link: TeamLink = get("projects", changes, team::TEAM);
        let row = link.workspace_of(OTHER_PROJECT).expect("the new workspace is listed");
        assert_eq!((row.id.as_str(), row.members, row.online), (made.id.as_str(), 1, 1));
        let read: Workspace = get("projects", changes, &workspace_path(&made.id));
        assert_eq!(read.id, made.id);
        // The one who made it invites.
        let invite: Invite = from_value(&post("projects", changes, &invite_path(&made.id), &nothing()).unwrap());
        assert!(invite.link.starts_with("argus-team:") && invite.code.len() == 6);
    }

    #[test]
    fn an_invite_is_the_admins_and_is_shown_by_its_answer_alone() {
        let changes = &mut Changes::new();
        assert!(
            post("projects", changes, &invite_path(WS), &nothing()).is_err(),
            "a participant"
        );
        let invite: Invite = from_value(&post("team-new", changes, &invite_path(WS), &nothing()).unwrap());
        assert!(invite.link.starts_with("argus-team:"));
        assert_eq!(invite.code.len(), 6);
        // Ten minutes from now, on the clock of this computer.
        let now = crate::ui::widgets::unix_now();
        assert!(team::unix_of(&invite.expires_at).is_some_and(|ends| ends > now && ends <= now + 600));
        // The workspace says that an invite is open and when it ends, and nothing more of it.
        let workspace = {
            let path = workspace_path(WS);
            let (segments, query) = segments(&path);
            answer(&reader("team-new"), changes, &segments, query, NOW).unwrap()
        };
        let text = workspace.to_string();
        assert!(!text.contains(&invite.link) && !text.contains(&invite.code));
        let read: Workspace = from_value(&workspace);
        let state = read.invite.expect("an invite is open");
        assert!(state.open && state.expires_at == invite.expires_at);
        post("team-new", changes, &close_invite_path(WS), &nothing()).unwrap();
        let read: Workspace = get("team-new", changes, &workspace_path(WS));
        assert!(read.invite.is_none_or(|invite| !invite.open));
    }

    fn ask_to_join(state: &'static str, changes: &mut Changes, code: &str) -> Result<Value, ApiError> {
        let body = join_body("argus-team:O5PWGYLSOQ5GGYLSOQ", code, "Saraa");
        post(state, changes, team::JOIN, &body)
    }

    #[test]
    fn joining_waits_for_the_admin_and_then_lets_in() {
        let changes = &mut Changes::new();
        let asked: JoinAnswer = from_value(&ask_to_join("projects", changes, "K7M2QX").unwrap());
        assert_eq!(asked.join.state, team::state::WAITING);
        let waiting = |link: &TeamLink| link.joining.iter().find(|j| j.id == asked.join.id).cloned();
        let mut link: TeamLink = get("projects", changes, team::TEAM);
        let now = waiting(&link).expect("the request is listed");
        assert_eq!((now.state.as_str(), now.host.as_str()), (team::state::WAITING, HOST));
        // The host is looked for before anybody there can see the request.
        assert_eq!(now.reached, Some(false));
        let id = format!("w_{}", asked.join.id);
        assert!(link.workspaces.iter().all(|row| row.id != id));
        for _ in 0..ANSWERED_AFTER {
            link = get("projects", changes, team::TEAM);
            assert_eq!(waiting(&link).and_then(|joining| joining.reached), Some(true));
        }
        assert_eq!(waiting(&link).expect("it stays listed").state, team::state::JOINED);
        let row = link.workspaces.iter().find(|row| row.id == id);
        let row = row.expect("the workspace is there").clone();
        assert_eq!(
            (row.role.as_str(), row.name.as_str(), row.members),
            (team::VIEWER, HOST_WORKSPACE, 2)
        );
        // Nothing of it is connected yet: that is a click of its own.
        assert_eq!((row.project_id.as_str(), row.connected()), ("", 0));
        let workspace: Workspace = get("projects", changes, &workspace_path(&row.id));
        assert!(!workspace.is_admin() && !workspace.takes_part());
        assert_eq!(workspace.admin, HOST_ADMIN);
        assert!(
            workspace
                .members
                .iter()
                .any(|member| member.me && member.name == "Saraa")
        );
    }

    #[test]
    fn joining_says_what_is_wrong_with_what_was_typed() {
        let changes = &mut Changes::new();
        let wrong: JoinAnswer = from_value(&ask_to_join("projects", changes, WRONG_CODE).unwrap());
        assert_eq!(wrong.join.state, team::state::FAILED);
        assert!(wrong.join.why.is_some_and(|why| why.contains("code")));
        let refused: JoinAnswer = from_value(&ask_to_join("projects", changes, REFUSED_CODE).unwrap());
        assert_eq!(refused.join.state, team::state::WAITING);
        let mut link: TeamLink = get("projects", changes, team::TEAM);
        for _ in 0..ANSWERED_AFTER {
            link = get("projects", changes, team::TEAM);
        }
        let ended = link.joining.iter().find(|j| j.id == refused.join.id).unwrap();
        assert_eq!(ended.state, team::state::REFUSED);
        for (body, key) in [
            (join_body("https://example.test/x", "K7M2QX", "Saraa"), "`link`"),
            (join_body("argus-team:O5PWGYLSOQ5GGYLSOQ", "K7M", "Saraa"), "`code`"),
            (join_body("argus-team:O5PWGYLSOQ5GGYLSOQ", "K7M2QX", " "), "`name`"),
        ] {
            let why = error_of(post("projects", changes, team::JOIN, &body));
            assert!(why.starts_with(key), "{why}");
        }
        assert_eq!(
            error_of(ask_to_join("team-off", &mut Changes::new(), "K7M2QX")),
            "the team link is off"
        );
    }

    #[test]
    fn the_admin_admits_with_a_role_changes_it_and_removes() {
        let changes = &mut Changes::new();
        let tomo = "d09b5f37a2e84c16b3f70d9e15c8a42670e3b1f9d4a86c2507b9e1d38f4a6c52";
        let before: Workspace = get("team-admin", changes, &workspace_path(WS));
        assert!(before.members.iter().all(|member| member.id != tomo));
        // Nobody is admitted without a role, or as an admin.
        for role in [json!({ "admit": true }), json!({ "admit": true, "role": "admin" })] {
            assert!(post("team-admin", changes, &join_request_path("j_1"), &role).is_err());
        }
        post(
            "team-admin",
            changes,
            &join_request_path("j_1"),
            &admit_body(team::VIEWER),
        )
        .unwrap();
        let link: TeamLink = get("team-admin", changes, team::TEAM);
        assert!(link.joins.is_empty());
        assert_eq!(link.workspaces[0].members, 3);
        let role_of = |workspace: &Workspace| {
            let member = workspace.members.iter().find(|member| member.id == tomo);
            member.map(|member| (member.name.clone(), member.role.clone()))
        };
        let workspace: Workspace = get("team-admin", changes, &workspace_path(WS));
        assert_eq!(role_of(&workspace), Some(("Tomo".into(), team::VIEWER.into())));
        let changed: Workspace = from_value(
            &post(
                "team-admin",
                changes,
                &member_path(WS, tomo),
                &role_body(team::PARTICIPANT),
            )
            .unwrap(),
        );
        assert_eq!(role_of(&changed), Some(("Tomo".into(), team::PARTICIPANT.into())));
        assert!(
            post(
                "team-admin",
                changes,
                &member_path(WS, tomo),
                &json!({ "role": "admin" })
            )
            .is_err()
        );
        // The admin stays, and stays the admin.
        let me = before.me.clone();
        assert_eq!(
            error_of(post("team-admin", changes, &member_path(WS, &me), &remove_body())),
            "the admin stays the admin"
        );
        assert_eq!(
            error_of(post("team-admin", changes, &member_path(WS, "nobody"), &remove_body())),
            "no such member"
        );
        let removed: Workspace =
            from_value(&post("team-admin", changes, &member_path(WS, tomo), &remove_body()).unwrap());
        assert_eq!(role_of(&removed), None);
        assert_eq!(removed.members.len(), before.members.len());
        // Somebody who is not the admin changes nobody.
        let changes = &mut Changes::new();
        assert!(
            post(
                "projects",
                changes,
                &member_path(WS, tomo),
                &role_body(team::PARTICIPANT)
            )
            .is_err()
        );
        assert!(post("projects", changes, &member_path(WS, tomo), &remove_body()).is_err());
    }

    #[test]
    fn a_branch_is_shared_once_and_not_by_a_viewer() {
        let changes = &mut Changes::new();
        let before: Workspace = get("projects", changes, &workspace_path(WS));
        let made: SharedAnswer =
            from_value(&post("projects", changes, &share_path(WS), &share_body("fix/receipt-mail")).unwrap());
        assert!(made.shared.mine && made.shared.branch == "fix/receipt-mail");
        assert_eq!(made.shared.head.len(), 40);
        let after: Workspace = get("projects", changes, &workspace_path(WS));
        assert_eq!(after.shared.len(), before.shared.len() + 1);
        assert_eq!(
            error_of(post(
                "projects",
                changes,
                &share_path(WS),
                &share_body("fix/receipt-mail")
            )),
            "this branch is shared already"
        );
        assert_eq!(
            error_of(post("projects", changes, &share_path(WS), &share_body(" "))),
            "`branch` is not the name of a branch"
        );
        // What was shared a moment ago can be taken back.
        post("projects", changes, &unshare_path(WS, &made.shared.id), &nothing()).unwrap();
        let back: Workspace = get("projects", changes, &workspace_path(WS));
        assert_eq!(back.shared.len(), before.shared.len());
        assert_eq!(
            error_of(post(
                "team-viewer",
                &mut Changes::new(),
                &share_path(WS),
                &share_body("main")
            )),
            "a viewer cannot share code"
        );
    }

    #[test]
    fn open_changes_are_shown_from_the_switch_on_and_no_longer_after_it() {
        use crate::api::team::show_open_body;
        let changes = &mut Changes::new();
        let before: Workspace = get("projects", changes, &workspace_path(WS));
        assert!(!before.show_open, "off until somebody switches it on");
        for show in [true, false] {
            let answer = post("projects", changes, &workspace_path(WS), &show_open_body(show)).unwrap();
            assert_eq!(from_value::<Workspace>(&answer).show_open, show);
            let again: Workspace = get("projects", changes, &workspace_path(WS));
            assert_eq!(again.show_open, show);
        }
        let wrong = json!({ "show_open": "yes" });
        assert!(post("projects", changes, &workspace_path(WS), &wrong).is_err());
    }

    #[test]
    fn whether_the_agents_read_is_set_by_anybody_and_the_name_by_the_admin() {
        let changes = &mut Changes::new();
        let read: Workspace =
            from_value(&post("projects", changes, &workspace_path(WS), &agents_read_body(false)).unwrap());
        assert!(!read.agents_read);
        let again: Workspace = get("projects", changes, &workspace_path(WS));
        assert!(!again.agents_read);
        assert!(
            post(
                "projects",
                changes,
                &workspace_path(WS),
                &json!({ "agents_read": "no" })
            )
            .is_err()
        );
        assert!(post("projects", changes, &workspace_path(WS), &rename_body("other")).is_err());
        let named: Workspace =
            from_value(&post("team-admin", changes, &workspace_path(WS), &rename_body("cart-team")).unwrap());
        assert_eq!(named.name, "cart-team");
        // The list of the workspaces says the new name too.
        let link: TeamLink = get("team-admin", changes, team::TEAM);
        assert_eq!(link.workspaces[0].name, "cart-team");
        assert!(post("team-admin", changes, &workspace_path(WS), &rename_body(" ")).is_err());
    }
}

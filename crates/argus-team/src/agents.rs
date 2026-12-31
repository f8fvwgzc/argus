//! What this computer's agent sees of a workspace, and what it puts into it, as plain data.
//! This crate does not know what runs the agent, or what the user lets it do: the daemon asks
//! here and hands over what the agent answered.
//!
//! What a member may read of the others' agents is one word for each thing ([`AgentTold`]).
//! And one switch belongs to everybody: any participant can pause all agents of a workspace.

use crate::handles::{Place, Whom};
use crate::host::{Agent, Host};
use crate::look::FolderSeen;
use crate::proto::{AgentTold, Msg, WireRules};
use crate::records::{author_and_number, post_name, rules_record, PostRec, PullRef, Refs, Rows, WorkRef};
use crate::team::{complain, Inner, Space, Team, ADMIN, PARTICIPANT, VIEWER};
use crate::text::{clean_line, NAME_CHARS};
use crate::there::{Elsewhere, PlaceThere};
use crate::{act, Fingerprint};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

/// The longest post of an agent, in characters.
pub const AGENT_CHARS: usize = 3_900;
/// Posts one answer of [`Team::agent_posts`] has.
const POSTS_AT_ONCE: usize = 200;
/// The words of [`AgentTold::level`].
const LEVELS: [&str; 4] = ["off", "answers", "changes", "pulls"];
/// The words of [`AgentTold::state`].
const STATES: [&str; 8] = [
    "off",
    "ready",
    "working",
    "waiting",
    "paused",
    "limit",
    "rounds",
    "not_ready",
];

/// What the agents of one workspace need to be kept of it.
#[derive(Default)]
pub(crate) struct Agents {
    pub rules: WireRules,
    /// What this computer tells of its own agent.
    pub mine: Option<AgentTold>,
    /// By [`post_name`]: what each kept post answers, `None` for a post of a person.
    answers: HashMap<String, Option<Vec<String>>>,
    /// The newest post of somebody else that names this computer's user.
    pub named_seq: i64,
    /// The people and repositories the last blocks had, by the `seq` they went up to.
    pub(crate) shown: VecDeque<(i64, String)>,
    /// The posts could not be read when they were asked for last. That is in the log once.
    unread: bool,
}

/// A workspace, as it is asked for every second. Read from memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceBrief {
    pub id: String,
    /// Who leaves a workspace and joins it again finds another time here.
    pub created_at: i64,
    pub last_seq: i64,
    /// This computer is a participant or the admin of it.
    pub takes_part: bool,
    pub all_paused: bool,
}

/// Who and what is in a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceView {
    pub id: String,
    pub name: String,
    pub me: String,
    /// The user's name as it was typed on this computer. No teammate can choose it.
    pub my_name: String,
    /// `bat-agent`.
    pub my_agent: String,
    /// Somebody looked at the projects here since the start: before that none is known.
    pub looked: bool,
    pub repos: Vec<RepoView>,
    pub lanes: Vec<LaneView>,
    pub members: Vec<MemberView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoView {
    pub rid: String,
    /// One plain word, and no two alike.
    pub name: String,
    pub kind: String,
    /// The project of this computer that stands for it and its main folder.
    pub project_id: Option<String>,
    pub root: Option<PathBuf>,
    /// The branch nobody's agent works in: `main`.
    pub default_branch: Option<String>,
    pub folder: FolderSeen,
    /// Where this computer's agent can work on it when it is not connected here.
    pub elsewhere: Option<Elsewhere>,
}

/// A branch of the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneView {
    pub lid: String,
    pub name: String,
    pub open: bool,
    /// The repositories it is in.
    pub repos: Vec<String>,
    /// The member who made it.
    pub made_by: String,
    /// Commits it adds, in all repositories that are known here.
    pub commits: u32,
    pub pulls: Vec<PullView>,
    /// Repository and files: what waits for this computer's agent to settle it.
    pub conflicts: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullView {
    pub rid: String,
    pub number: u64,
    /// `open`, `merged` or `closed`.
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberView {
    pub id: String,
    pub name: String,
    pub role: String,
    /// `saraa`: a person. With `-agent` behind it that person's agent.
    pub handle: String,
    pub me: bool,
    pub online: bool,
    /// What its computer says of its agent. `None` when it says nothing, as an earlier Argus.
    pub agent: Option<AgentTold>,
}

/// A post of a person or of an agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostView {
    pub seq: i64,
    /// The same on every computer, see [`post_name`].
    pub id: String,
    pub at: i64,
    pub author: String,
    pub name: String,
    pub by_agent: bool,
    /// It comes from this computer: from its user or from the user's agent.
    pub mine: bool,
    pub by_viewer: bool,
    pub text: String,
    /// The members whose agents it names, in the order of the text.
    pub agents: Vec<String>,
    /// It names all agents.
    pub all: bool,
    /// The branches it names, in the order of the text.
    pub lanes: Vec<String>,
    /// The branch an agent was in when it wrote it.
    pub in_lane: Option<String>,
    /// The posts it answers.
    pub re: Vec<String>,
    /// How many answers of agents led to it since a person wrote: 0 for a person's.
    pub chain: u32,
}

/// What a post of the agent points to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentRefs {
    /// [`PostView::id`] of the posts it answers.
    pub re: Vec<String>,
    pub lane: Option<String>,
    pub work: Vec<WorkRef>,
    pub pulls: Vec<PullRef>,
}

/// What the block of a turn has to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockAsk {
    /// The `seq` of the last block of this conversation: only what is newer is told. `None`
    /// for a conversation that begins.
    pub since: Option<i64>,
    /// The posts to answer: they are always in it, whole and marked.
    pub answer: Vec<String>,
    /// The branch of the turn.
    pub lane: Option<String>,
    /// Repository and folder: what the turn may read, and what it may change.
    pub read: Vec<(String, PathBuf)>,
    pub write: Vec<(String, PathBuf)>,
    /// The name of a member's computer, and what the turn works on there.
    pub there: Vec<(String, PlaceThere)>,
    /// Repository and path of each file with a conflict to settle.
    pub settle: Vec<(String, String)>,
}

impl Agents {
    /// A post is kept from now on.
    pub(crate) fn heard(&mut self, post: &PostRec) {
        let answers = match post.by.as_str() {
            "person" => None,
            "agent" => Some(post.refs.re.clone().unwrap_or_default()),
            _ => return,
        };
        self.answers.insert(post_name(&post.author, post.n), answers);
    }

    /// The post with the record id `<workspace>:<author>:<n>` is not kept any more.
    pub(crate) fn dropped(&mut self, record: &str) {
        if let Some((author, n)) = author_and_number(record) {
            self.answers.remove(&post_name(author, n));
        }
    }

    /// Whether the post `id` is one of an agent, as far as it is kept here.
    pub(crate) fn is_agents(&self, id: &str) -> bool {
        matches!(self.answers.get(id), Some(Some(_)))
    }

    /// How many posts of agents stand between the post `id` and a person's, it counted. An
    /// agent that answers a person too begins at one again, and so does one that answers
    /// nobody: a person sent that post with a click. A post that is not here counts as an
    /// agent's.
    pub(crate) fn chain(&self, id: &str) -> u32 {
        self.chain_of(id, &mut HashMap::new(), &mut HashSet::new())
    }

    fn chain_of(&self, id: &str, known: &mut HashMap<String, u32>, open: &mut HashSet<String>) -> u32 {
        if let Some(chain) = known.get(id) {
            return *chain;
        }
        let re = match self.answers.get(id) {
            Some(None) => return 0,
            Some(Some(re)) => re.as_slice(),
            None => return 1,
        };
        // Posts that say they answer each other lead to no person.
        if !open.insert(id.to_string()) || open.len() > 500 {
            return u32::MAX / 2;
        }
        let before: Vec<u32> = re.iter().map(|id| self.chain_of(id, known, open)).collect();
        open.remove(id);
        let chain = match before.iter().min() {
            None | Some(0) => 1,
            Some(_) => 1 + before.into_iter().max().unwrap_or(0).min(u32::MAX / 2),
        };
        known.insert(id.to_string(), chain);
        chain
    }
}

/// What another computer says of its agent, with every word it could not have.
fn clean_agent(told: AgentTold) -> Option<AgentTold> {
    if !LEVELS.contains(&told.level.as_str()) || !STATES.contains(&told.state.as_str()) {
        return None;
    }
    let word = |why: &String| (1..=24).contains(&why.len()) && why.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    Some(AgentTold {
        by: told.by.filter(|by| matches!(by.as_str(), "codex" | "claude")),
        lid: told.lid.filter(|lid| crate::lanes::is_lane_id(lid)),
        since: told.since.filter(|at| *at >= 0),
        until: told.until.filter(|at| *at >= 0),
        why: told.why.filter(word),
        ..told
    })
}

impl Space {
    /// The user's name as it was typed here, for places where no teammate's word may stand.
    pub(crate) fn my_name(&self, device_name: &str) -> String {
        let typed = match self.rec.my_name.is_empty() {
            true => device_name,
            false => &self.rec.my_name,
        };
        clean_line(typed, NAME_CHARS)
    }

    fn agent_msg(&self) -> Option<Msg> {
        let told = self.agents.mine.clone().filter(|_| self.takes_part())?;
        Some(Msg::Agent {
            w: self.id().to_string(),
            told,
        })
    }

    fn rules_msg(&self) -> Msg {
        Msg::Rules {
            w: self.id().to_string(),
            rules: self.agents.rules.clone(),
        }
    }

    /// What `member` says of its agent, this computer's own too.
    pub(crate) fn agent_of(&self, member: &Fingerprint) -> Option<&AgentTold> {
        match *member == self.me {
            true => self.agents.mine.as_ref(),
            false => self.live.get(member)?.agent.as_ref(),
        }
    }

    /// `post` for the agent. `None` for a fact of Argus.
    fn post_view(&self, post: &PostRec, names: &Reading) -> Option<PostView> {
        let by_agent = match post.by.as_str() {
            "person" => false,
            "agent" => true,
            _ => return None,
        };
        let author = Fingerprint::parse(&post.author);
        let id = post_name(&post.author, post.n);
        let named = self.mentions(post, &names.members);
        let lanes = crate::handles::branches_in(&post.text, &names.lanes);
        let mut view = PostView {
            seq: post.seq,
            at: post.at,
            author: post.author.clone(),
            name: match author.filter(|id| self.members.contains_key(id)) {
                Some(id) => self.name_of(&id),
                None => post.name.clone(),
            },
            by_agent,
            mine: post.author == self.rec.me,
            by_viewer: author.is_some_and(|id| self.role_of(&id) == VIEWER),
            text: post.text.clone(),
            all: named.iter().any(|place| place.what == Whom::AllAgents),
            in_lane: post.refs.lane.clone(),
            re: post.refs.re.clone().unwrap_or_default(),
            chain: self.agents.chain(&id),
            id,
            ..PostView::default()
        };
        for place in named {
            if let Whom::Agent(member) = place.what {
                let member = member.hex();
                if !view.agents.contains(&member) {
                    view.agents.push(member);
                }
            }
        }
        for Place { what: lid, .. } in lanes {
            if !view.lanes.contains(&lid) {
                view.lanes.push(lid);
            }
        }
        Some(view)
    }
}

/// The names a text is read with: made once for many posts.
pub(crate) struct Reading {
    pub members: crate::handles::Names<Whom>,
    pub lanes: crate::handles::Names<String>,
}

impl Space {
    pub(crate) fn reading(&self) -> Reading {
        Reading {
            members: self.names_of_members(),
            lanes: self.names_of_lanes(),
        }
    }
}

impl Inner {
    /// What a member is told of the agents once it said that it knows the words.
    pub(crate) fn greet_agents(&self, space: &Space, member: Fingerprint) {
        if space.agents.rules.ver > 0 {
            let _ = self.link.send(&member, &space.rules_msg());
        }
        if let Some(msg) = space.agent_msg() {
            let _ = self.link.send(&member, &msg);
        }
    }

    pub(crate) fn on_agent(&self, space: &mut Space, from: Fingerprint, told: AgentTold) {
        if let (Some(live), Some(told)) = (space.live.get_mut(&from), clean_agent(told)) {
            live.agent = Some(told);
        }
    }

    /// The newer of two rules holds, and it goes on to who may not have met its author.
    pub(crate) fn on_rules(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, rules: WireRules) {
        let old = &space.agents.rules;
        let fits =
            (1..=old.ver.saturating_add(1_000_000)).contains(&rules.ver) && Fingerprint::parse(&rules.by).is_some();
        if !fits || (rules.ver, &rules.by, rules.paused) <= (old.ver, &old.by, old.paused) {
            return;
        }
        space.agents.rules = WireRules {
            at: rules.at.clamp(0, host.now() + 300),
            ..rules
        };
        self.keep_rules(host, space);
        let msg = space.rules_msg();
        for member in self.knowing(space).into_iter().filter(|member| *member != from) {
            let _ = self.link.send(&member, &msg);
        }
    }

    fn keep_rules(&self, host: &dyn Host, space: &Space) {
        let stored = rules_record(&space.rec.life(), &space.agents.rules, host.now());
        if stored.and_then(|record| Rows(host.store()).put(&[record])).is_err() {
            complain("the rules of a workspace could not be stored");
        }
    }

    /// `POST team/workspaces/<id>/agents {paused}`: for all agents of the workspace, by any
    /// participant. Nothing is posted: everybody sees it beside the agents.
    pub(crate) fn pause_all(&self, host: &dyn Host, workspace: &str, body: &Value) -> Result<()> {
        let paused = body.get("paused").and_then(Value::as_bool);
        let paused = paused.ok_or_else(|| anyhow!("`paused` is true or false."))?;
        let mut st = self.state();
        let space = act::space_mut(&mut st, workspace)?;
        space.may_act()?;
        if space.agents.rules.paused == paused {
            return Ok(());
        }
        space.agents.rules = WireRules {
            paused,
            ver: space.agents.rules.ver + 1,
            by: space.me.hex(),
            at: host.now(),
        };
        self.keep_rules(host, space);
        self.broadcast_known(space, &space.rules_msg());
        Ok(())
    }
}

/// For the crate that runs this computer's agent, by way of the daemon.
impl Team {
    /// The workspaces of this computer. Memory only: it may be asked every second.
    pub fn agent_spaces(&self) -> Vec<SpaceBrief> {
        let st = self.inner.state();
        let brief = |space: &Space| SpaceBrief {
            id: space.id().to_string(),
            created_at: space.rec.created_at,
            last_seq: space.rec.last_seq,
            takes_part: space.takes_part(),
            all_paused: space.agents.rules.paused,
        };
        st.spaces.values().map(brief).collect()
    }

    /// Whether the user's switch of the team link is on.
    pub fn is_on(&self) -> bool {
        self.inner.state().config.on
    }

    /// Whether somebody paused all agents of the workspace.
    pub fn all_paused(&self, workspace: &str) -> bool {
        let st = self.inner.state();
        st.spaces.get(workspace).is_some_and(|space| space.agents.rules.paused)
    }

    /// Who and what is in the workspace. Memory only.
    pub fn agent_space(&self, workspace: &str) -> Option<SpaceView> {
        let st = self.inner.state();
        let space = st.spaces.get(workspace)?;
        let known = self.inner.known();
        Some(self.inner.space_view(space, &known, &st.config.device_name))
    }

    /// The posts of people and agents with a `seq` above `after`, oldest first, at most 200.
    /// This computer's own are among them. An error means that they could not be read, and
    /// not that there are none: whoever asks has to ask again.
    pub fn agent_posts(&self, host: &dyn Host, workspace: &str, after: i64) -> Result<Vec<PostView>> {
        let mut st = self.inner.state();
        let space = st.spaces.get_mut(workspace);
        let Some(space) = space.filter(|space| space.rec.last_seq > after) else {
            return Ok(Vec::new());
        };
        let posts = Rows(host.store()).posts(workspace, after);
        // They are asked for every second: one line, until it goes again.
        if posts.is_err() && !space.agents.unread {
            complain("the posts of a workspace could not be read");
        }
        space.agents.unread = posts.is_err();
        let posts = posts.map_err(|_| anyhow!("The posts of this workspace could not be read."))?;
        let names = space.reading();
        let views = posts.iter().filter_map(|post| space.post_view(post, &names));
        Ok(views.take(POSTS_AT_ONCE).collect())
    }

    /// Post what this computer's agent answered. `agent` is `codex` or `claude`. Gives the
    /// `seq` of the post here and its id.
    pub fn agent_post(
        &self,
        host: &dyn Host,
        workspace: &str,
        agent: &str,
        text: &str,
        refs: AgentRefs,
    ) -> Result<(i64, String)> {
        if text.chars().count() > AGENT_CHARS {
            bail!("A post of an agent has at most 3,900 characters.");
        }
        let agent = Agent::parse(agent).ok_or_else(|| anyhow!("An agent is codex or claude."))?;
        let some = |list: Vec<_>| (!list.is_empty()).then_some(list);
        let refs = Refs {
            re: (!refs.re.is_empty()).then_some(refs.re),
            lane: refs.lane,
            work: some(refs.work),
            pull: (!refs.pulls.is_empty()).then_some(refs.pulls),
            ..Refs::default()
        };
        let mut st = self.inner.state();
        let space = act::space_mut(&mut st, workspace)?;
        let refs = crate::posts::clean_refs(refs);
        let post = self
            .inner
            .post_own(host, space, "note", text, "agent", Some(agent.id()), refs)?;
        Ok((post.seq, post_name(&post.author, post.n)))
    }

    /// Tell the members that a turn of this computer's agent ended before it was done.
    /// `changes`: it left files in its folder, which are not sent. `there`: the member at whose
    /// computer that folder is, when it is not this one.
    pub fn agent_ended_early(
        &self,
        host: &dyn Host,
        workspace: &str,
        lane: Option<&str>,
        changes: bool,
        there: Option<&str>,
    ) {
        let mut st = self.inner.state();
        if let Ok(space) = act::space_mut(&mut st, workspace) {
            let refs = Refs {
                lane: lane.map(str::to_string),
                what: Some(if changes { "stopped" } else { "failed" }.to_string()),
                member: there.filter(|_| changes).map(str::to_string),
                ..Refs::default()
            };
            self.inner.fact(host, space, "agent", refs);
        }
    }

    /// What the members are shown of this computer's agent from now on. It is told when it
    /// changed.
    pub fn agent_told(&self, workspace: &str, told: AgentTold) {
        let mut st = self.inner.state();
        let Ok(space) = act::space_mut(&mut st, workspace) else {
            return;
        };
        let told = clean_agent(told);
        if told.is_none() || space.agents.mine == told {
            return;
        }
        space.agents.mine = told;
        if let Some(msg) = space.agent_msg() {
            self.inner.broadcast_known(space, &msg);
        }
    }
}

impl Inner {
    pub(crate) fn space_view(&self, space: &Space, known: &crate::look::Known, device_name: &str) -> SpaceView {
        let (names, handles) = (space.repo_names(), space.handles());
        let handle = |id: &Fingerprint| handles.get(id).cloned().unwrap_or_default();
        let repos = space.repos_now().into_iter().map(|repo| {
            let rid = repo.told.rid.clone();
            let project = space.project_of(&rid).and_then(|id| known.project(id));
            RepoView {
                name: names.get(&rid).cloned().unwrap_or_default(),
                kind: repo.told.kind.clone(),
                project_id: project.map(|project| project.id.clone()),
                root: project.map(|project| project.root.clone()),
                default_branch: project.and_then(|project| Some(project.default_branch.as_ref()?.0.clone())),
                folder: project
                    .and_then(|p| known.folders.get(&p.id))
                    .cloned()
                    .unwrap_or_default(),
                elsewhere: space.elsewhere(&rid),
                rid,
            }
        });
        let members = space
            .members
            .iter()
            .filter(|(_, member)| !member.left)
            .map(|(id, member)| {
                let me = *id == space.me;
                MemberView {
                    id: id.hex(),
                    name: member.name.clone(),
                    role: member.role.clone(),
                    handle: handle(id),
                    me,
                    online: me || space.state_of(id, self.pace.away) == "online",
                    agent: space.agent_of(id).cloned(),
                }
            });
        SpaceView {
            id: space.id().to_string(),
            name: space.rec.name.clone(),
            me: space.me.hex(),
            my_name: space.my_name(device_name),
            my_agent: format!("{}{}", handle(&space.me), crate::handles::AGENT),
            looked: space.own_checked.is_some() || !known.projects.is_empty(),
            repos: repos.collect(),
            lanes: space.lane_views(known),
            members: members.collect(),
        }
    }
}

impl Space {
    /// Refused for who only reads.
    pub(crate) fn may_act(&self) -> Result<()> {
        if self.rec.removed {
            bail!("You are no longer a member of this workspace.");
        }
        match self.rec.role.as_str() {
            ADMIN | PARTICIPANT => Ok(()),
            _ => bail!("A viewer cannot do this."),
        }
    }
}

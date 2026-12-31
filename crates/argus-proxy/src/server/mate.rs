//! The agent of this computer in the workspaces of its teams, inside the daemon:
//! [`argus_mate::Mate`] and what it needs here.
//!
//! The mate decides when a turn starts, what it is asked and what becomes of it. It knows
//! neither the team's link nor the board. The daemon stands between them: it reads the
//! workspace from the team, lets the board run the program, asks the team for the copies of
//! a branch and hands the answer to the channel. It decides nothing by itself.
//!
//! The worker starts with the team and not before, so a daemon without a team has none. No
//! lock is held here while git, a program or the network works.

use super::there::{Began, Behind, Reach};
use super::{lock, lock_within, Daemon, RepoState, BRIEF_WAIT};
use anyhow::{anyhow, Result};
use argus_board::{Board, Unfit, Visit, VisitEnd};
use argus_mate::{
    Answer, BlockAsk, Branch, Conflict, Copied, Elsewhere, End, Level, Mate, Member, NoWork, NotReady, Open, Place,
    Post, PostRefs, Posted, PullAsk, Pulled, Ran, Ready, Reason, Repo, Run, Sent, Space, Standing, ThereAsk, Told,
    View, Work, WorkThere,
};
use argus_projects::Call;
use argus_providers::{Cli, ProviderId, Use};
use argus_retrieve::{evidence_pack, PackOptions};
use argus_store::GraphStore;
use argus_team::records::{PullRef, WorkRef};
use argus_team::{agents, lanes, proto, there, Team};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// A turn does not start with less than this free on the disk of the data folder.
const FREE_MIN: u64 = 1 << 30;
/// Tokens of what the graph has for a turn.
const PACK: usize = 2_000;
const PACK_HEADER: &str = "# Where this is in the code";

/// What the daemon keeps for the agent.
#[derive(Default)]
pub(super) struct MateSide {
    mate: Mate,
    /// The copies of the turns that go on, by the id of the turn: while they are here
    /// nobody else changes them.
    works: Mutex<HashMap<String, Held>>,
    /// What stands behind the addresses of the runs that go on, by their keys.
    pub(super) keys: Mutex<HashMap<String, Arc<Behind>>>,
    /// In place of the team's own way to the other computers.
    pub(super) reach: OnceLock<Arc<dyn Reach>>,
}

/// What a turn has until it ends: copies on this computer, or work at another member's.
enum Held {
    Here(lanes::Work),
    There(Began),
}

impl MateSide {
    /// Who works in this folder now, as the beginning of a sentence.
    pub(super) fn works_in(&self, folder: &Path) -> Option<String> {
        self.mate.works_in(folder)
    }

    /// No turn starts any more. Those that go on end with the board.
    pub(super) fn close(&self) {
        self.mate.close();
    }

    /// Add what is known of the agent to the key `team` of `GET status`.
    pub(super) fn add_counts(&self, status: &mut Value) {
        let counts = self.mate.counts();
        add(status, counts.needs);
        status["working"] = json!(counts.working);
    }
}

/// So many more things wait for the user.
fn add(answer: &mut Value, needs: usize) {
    if needs > 0 {
        answer["needs"] = json!(answer["needs"].as_u64().unwrap_or(0) + needs as u64);
    }
}

/// The program of a turn.
struct Chosen {
    pick: Use,
    cli: Cli,
    label: String,
}

impl Daemon {
    /// The worker, right after the team was made: it reads the workspaces from it. A second
    /// call does nothing.
    pub(super) fn start_mate(&self) {
        let host: Weak<dyn argus_mate::Host> = self.me.clone();
        self.mate.mate.start(host);
    }

    fn mate_host(&self) -> Result<Arc<dyn argus_mate::Host>> {
        let daemon = self.me.upgrade().ok_or_else(|| anyhow!("Argus is closing."))?;
        Ok(daemon)
    }

    /// Answer a call of the app: the agent's own calls first, which are below the paths of
    /// the team, then the team's, with what is known of the agent in the answer.
    pub(super) fn workspace_api(&self, team: &Team, call: &Call) -> Result<Value> {
        let host = self.team_host()?;
        let mut answer = match Mate::handles(call.path) {
            false => team.handle(&host, call)?,
            true => match self.mate.mate.handle(&self.mate_host()?, call)? {
                Answer::Json(answer) => return Ok(answer),
                Answer::Workspace(id) => {
                    let path = format!("team/workspaces/{id}");
                    let shown = Call {
                        method: "GET",
                        path: &path,
                        query: "",
                        body: &Value::Null,
                        local: call.local,
                    };
                    team.handle(&host, &shown)?
                }
            },
        };
        if let Some(id) = left(call) {
            // The workspace is left either way. Records that stay are never read again: they
            // are of the time it was joined at.
            let _ = self.mate.mate.forget(self, id);
        }
        self.with_agent(&mut answer);
        Ok(answer)
    }

    /// Fill the keys about the agent in an answer of the team: in the list of workspaces, and
    /// in one workspace, which some answers have as `workspace` beside other things.
    fn with_agent(&self, answer: &mut Value) {
        if let Some(list) = answer.get_mut("workspaces").and_then(Value::as_array_mut) {
            for space in list {
                let Some(id) = space["id"].as_str().map(str::to_string) else {
                    continue;
                };
                space["agent"] = self.mate.mate.agent_short_json(self, &id);
                add(space, usize::from(self.mate.mate.needs(&id)));
            }
            return;
        }
        let space = match answer.get("workspace").is_some_and(Value::is_object) {
            true => &mut answer["workspace"],
            false => answer,
        };
        // Only a whole workspace has this key beside its members.
        if space.get("members").is_none() || !space.get("agent").is_some_and(Value::is_null) {
            return;
        }
        let Some(id) = space["id"].as_str().map(str::to_string) else {
            return;
        };
        space["agent"] = self.mate.mate.agent_json(self, &id);
    }

    /// Post what an agent of the board wrote for the team. False when it is for the user to
    /// post: with the agent of the workspace off, and as long as the link is.
    pub(super) fn post_board_note(&self, team: &Team, project_id: &str, program: &str, note: &str) -> bool {
        team.is_on() && self.mate.mate.board_note(self, project_id, program, note)
    }

    /// What a turn would use now: `own`, or the choice of the settings.
    fn program_for(&self, own: Option<&Use>) -> Result<Chosen, NotReady> {
        let label = |pick: &Use| {
            let (name, model) = self.providers.describe(pick);
            // As its maker calls it, and as the members read it.
            let name = match pick.provider {
                ProviderId::Claude => "Claude Code",
                _ => name,
            };
            match pick.is_named() {
                true => format!("{name} · {model}"),
                false => name.to_string(),
            }
        };
        let route = self.providers.route(&argus_providers::Ask {
            // A turn that only answers runs a program too: a model behind an API cannot look
            // into the repositories.
            work: argus_providers::Work::Work,
            project: "",
            contexts: &[],
            status: None,
            own,
            name: &|_| None,
        });
        let not = |pick: Option<&Use>, reason: Reason| NotReady {
            program: pick.map_or_else(String::new, |pick| pick.provider.id().to_string()),
            label: pick.map(label).unwrap_or_default(),
            reason,
        };
        let pick = match (route.pick, route.error) {
            (Some(pick), None) => pick,
            (_, error) => {
                let state = own.and_then(|own| self.state_of(own.provider));
                let reason = match state.as_deref() {
                    Some("not_installed") => Reason::NotInstalled,
                    Some("not_signed_in") => Reason::NotSignedIn,
                    _ => Reason::Other(error.unwrap_or_default()),
                };
                return Err(not(own, reason));
            }
        };
        match self.providers.cli(pick.provider) {
            Ok(cli) => Ok(Chosen {
                label: label(&pick),
                cli,
                pick,
            }),
            Err(error) => Err(not(Some(&pick), Reason::Other(format!("{error:#}")))),
        }
    }

    /// How it stands with a provider, in the word of `GET providers`.
    fn state_of(&self, provider: ProviderId) -> Option<String> {
        let all = self.providers.handle(&Call {
            method: "GET",
            path: "providers",
            query: "",
            body: &Value::Null,
            local: true,
        });
        let all = all.ok()?;
        let mut all = all["providers"].as_array()?.iter();
        let found = all.find(|one| one["id"] == provider.id())?;
        found["state"].as_str().map(str::to_string)
    }
}

/// The workspace that this call has left, once it went well.
fn left<'a>(call: &Call<'a>) -> Option<&'a str> {
    let id = call.path.trim_end_matches('/').strip_prefix("team/workspaces/")?;
    id.strip_suffix("/leave").filter(|_| call.method == "POST")
}

fn elsewhere_of(seen: there::Elsewhere) -> Elsewhere {
    Elsewhere {
        member: seen.member,
        name: seen.name,
        state: match seen.state {
            there::Open::Yes => Open::Yes,
            there::Open::No => Open::No,
            there::Open::Old => Open::Old,
            there::Open::Away => Open::Away,
        },
    }
}

fn sent_of(sent: lanes::Sent) -> Sent {
    Sent {
        repo: sent.rid,
        commit: sent.commit,
        files: sent.files as usize,
        left_out: sent.left_out,
        marked: sent.marked,
        why: sent.why,
    }
}

fn not_started(why: String) -> Ran {
    Ran {
        end: End::NotStarted,
        why: Some(why),
        ..Ran::default()
    }
}

fn branch_of(lane: agents::LaneView) -> Branch {
    let conflicts = lane.conflicts.into_iter();
    Branch {
        id: lane.lid,
        name: lane.name,
        open: lane.open,
        repos: lane.repos,
        conflicts: conflicts.map(|(repo, files)| Conflict { repo, files }).collect(),
    }
}

fn member_of(member: agents::MemberView) -> Member {
    Member {
        id: member.id,
        name: member.name,
        agent: format!("{}-agent", member.handle),
        online: member.online,
        // A word of a newer Argus that is not known here counts as an agent that is off:
        // nobody waits for it.
        told: member.agent.map(|told| Told {
            level: Level::parse(&told.level).unwrap_or_default(),
            by: told.by,
            standing: Standing::parse(&told.state).unwrap_or_default(),
            branch: told.lid,
            since: told.since,
            until: told.until,
            why: told.why,
        }),
    }
}

fn post_of(post: agents::PostView) -> Post {
    Post {
        seq: post.seq,
        id: post.id,
        at: post.at,
        author: post.author,
        name: post.name,
        by_agent: post.by_agent,
        mine: post.mine,
        by_viewer: post.by_viewer,
        text: post.text,
        agents: post.agents,
        all: post.all,
        branches: post.lanes,
        branch: post.in_lane,
        re: post.re,
        chain: post.chain,
    }
}

fn places(places: &[Place]) -> Vec<(String, PathBuf)> {
    places
        .iter()
        .map(|place| (place.repo.clone(), place.path.clone()))
        .collect()
}

/// In front of what the graph of the code in `root` has. By the name of the folder alone: the
/// graph is that of the main folder, and a turn can run in a copy of the repository, or beside
/// it in an empty folder.
fn about_code(root: &Path) -> String {
    let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy();
    format!(
        "What Argus knows about the code of {}, worked out from the source. Start from these places instead of \
         searching, and read only the lines you need. The paths begin in the folder of that repository.",
        argus_projects::one_line(&name, 100)
    )
}

impl argus_mate::Host for Daemon {
    fn store(&self) -> &dyn GraphStore {
        &self.usage
    }

    fn data_dir(&self) -> PathBuf {
        self.cfg.data_dir.clone()
    }

    fn now(&self) -> i64 {
        Daemon::now(self)
    }

    fn is_linked(&self) -> bool {
        self.team_made().is_some_and(Team::is_on)
    }

    fn spaces(&self) -> Vec<Space> {
        let spaces = self.team_made().map(Team::agent_spaces).unwrap_or_default();
        let one = |space: agents::SpaceBrief| Space {
            id: space.id,
            created_at: space.created_at,
            last_seq: space.last_seq,
            takes_part: space.takes_part,
            paused: space.all_paused,
        };
        spaces.into_iter().map(one).collect()
    }

    fn view(&self, workspace: &str) -> Option<View> {
        let space = self.team_made()?.agent_space(workspace)?;
        let reach = self.reach().ok();
        let repos = space.repos.into_iter().map(|repo| Repo {
            elsewhere: reach
                .as_ref()
                .and_then(|reach| reach.elsewhere(&repo))
                .map(elsewhere_of),
            id: repo.rid,
            name: repo.name,
            project_id: repo.project_id,
            root: repo.root,
            default_branch: repo.default_branch,
        });
        Some(View {
            name: space.name,
            me: space.me,
            user: space.my_name,
            agent: space.my_agent,
            looked: space.looked,
            repos: repos.collect(),
            branches: space.lanes.into_iter().map(branch_of).collect(),
            members: space.members.into_iter().map(member_of).collect(),
        })
    }

    /// The oldest ones first, so many at a time.
    fn posts(&self, workspace: &str, after: i64) -> Result<Vec<Post>> {
        let team = self.team_made().ok_or_else(|| anyhow!("Argus is starting."))?;
        let posts = team.agent_posts(self, workspace, after)?;
        Ok(posts.into_iter().map(post_of).collect())
    }

    fn told(&self, workspace: &str, told: Told) {
        let Some(team) = self.team_made() else { return };
        let told = proto::AgentTold {
            level: told.level.id().to_string(),
            by: told.by,
            state: told.standing.id().to_string(),
            lid: told.branch,
            since: told.since,
            until: told.until,
            why: told.why,
        };
        team.agent_told(workspace, told);
    }

    fn ready(&self, pick: Option<&Use>) -> Result<Ready, NotReady> {
        let chosen = self.program_for(pick)?;
        let program = chosen.pick.provider.id().to_string();
        let not = |reason: Reason| NotReady {
            program: program.clone(),
            label: chosen.label.clone(),
            reason,
        };
        // A disk that does not say how much is free is taken to have enough.
        if argus_team::repo::free_bytes(&self.cfg.data_dir).is_some_and(|free| free < FREE_MIN) {
            return Err(not(Reason::DiskFull));
        }
        match Board::visit_fits(self, chosen.pick.provider, &chosen.cli) {
            Ok(()) => Ok(Ready {
                program,
                label: chosen.label,
            }),
            Err(Unfit::TooOld { version, needs }) => Err(not(Reason::TooOld { version, needs })),
            Err(Unfit::Other(why)) => Err(not(Reason::Other(why))),
        }
    }

    fn block(&self, ask: &BlockAsk) -> Option<argus_mate::Block> {
        let settle = ask.settle.iter().map(|(repo, path)| (repo.clone(), path.clone()));
        let there = ask.there.iter().map(|(name, place)| {
            let place = there::PlaceThere {
                rid: place.repo.clone(),
                write: place.write,
                at: place.at.clone(),
                moved: place.moved,
                conflict: place.conflict.clone(),
            };
            (name.clone(), place)
        });
        let asked = agents::BlockAsk {
            since: ask.since,
            answer: ask.answer.clone(),
            lane: ask.branch.clone(),
            read: places(&ask.read),
            write: places(&ask.write),
            settle: settle.collect(),
            there: there.collect(),
        };
        let block = self.team_made()?.agent_block(self, &ask.workspace, &asked)?;
        Some(argus_mate::Block {
            text: block.text,
            seq: block.seq,
        })
    }

    /// The code only: neither the user's facts nor earlier work is in it, as an answer is
    /// read by others. The words of the question are not repeated, they are a teammate's.
    fn graph(&self, project_id: &str, question: &str) -> String {
        let projects = argus_board::Host::projects(self);
        let Some(project) = projects.into_iter().find(|project| project.id == project_id) else {
            return String::new();
        };
        let Some(repo) = self.holding(&project.root) else {
            // For the next question.
            argus_board::Host::prepare(self, &project.root);
            return String::new();
        };
        let deadline = Instant::now() + BRIEF_WAIT;
        let state = lock_within(&repo.state, deadline.saturating_duration_since(Instant::now()));
        let Some(RepoState::Ready(server)) = state.as_deref() else {
            return String::new();
        };
        if server.rebuilding() {
            return String::new();
        }
        let options = PackOptions {
            budget: PACK,
            header: Some(PACK_HEADER.to_string()),
            ..PackOptions::default()
        };
        let pack = evidence_pack(server.store(), question, &options).ok();
        let Some(pack) = pack.filter(|pack| !pack.seeds.is_empty()) else {
            return String::new();
        };
        let top = server
            .store()
            .repository()
            .ok()
            .flatten()
            .map(|(top, _)| PathBuf::from(top));
        let top = top.unwrap_or_else(|| repo.root.clone());
        format!("{}\n\n{}", about_code(&top), pack.text.trim())
    }

    fn run(&self, run: Run, hear: &mut dyn FnMut(Value)) -> Ran {
        let chosen = match self.program_for(run.pick.as_ref()) {
            Ok(chosen) => chosen,
            // It was ready a moment ago.
            Err(not) => {
                let why = match not.reason {
                    Reason::Other(why) => why,
                    _ => "The program of your agent cannot run any more.".to_string(),
                };
                return not_started(why);
            }
        };
        // Only of this run, one that begins again has others: they are in its settings, and a
        // conversation that goes on gets them anew.
        let (mut key, mut at) = (None, None);
        if run.there {
            let began = match lock(&self.mate.works).get(&run.turn) {
                Some(Held::There(began)) => began.clone(),
                _ => return not_started("The work at the other computer did not begin.".to_string()),
            };
            let work = began.work.clone();
            let (made, mcp) = (self.key_for(&run.turn, began), argus_board::Host::mcp_url(self));
            match (made, mcp) {
                (Ok(made), Some(mcp)) => {
                    at = Some((made.addresses(&mcp), work));
                    key = Some(made);
                }
                (Err(error), _) => return not_started(format!("Your agent could not be started: {error:#}.")),
                (_, None) => return not_started("Argus is not ready for your agent yet.".to_string()),
            }
        }
        // Where the turn has a copy of the repository, the graph of the copy: that is the
        // code of its branch.
        let mut folders = run.write.iter().chain(&run.read);
        let first = folders.clone().next().unwrap_or(&run.folder);
        let graph = folders
            .find(|folder| Some(*folder) == run.graph.as_ref())
            .unwrap_or(first);
        let visit = Visit {
            graph: graph.clone(),
            id: run.turn.clone(),
            pick: chosen.pick,
            cli: chosen.cli,
            folder: run.folder,
            read: run.read,
            write: run.write,
            closed: Vec::new(),
            there: at.as_ref().map(|(addresses, _)| addresses.clone()),
            thread: run.thread,
            prompt: run.prompt,
            limit: Duration::from_secs(run.seconds),
        };
        let go = || self.board.visit(self, visit, &mut |item| hear(json!(item)));
        let (visited, over) = match &at {
            Some((_, work)) => self.while_open(&run.turn, work, go),
            None => (go(), None),
        };
        // From here on the addresses reach nothing, and no change is on its way any more.
        drop(key.take());
        Ran {
            end: match visited.end {
                VisitEnd::Answered => End::Answered,
                VisitEnd::Failed => End::Failed,
                VisitEnd::Stopped => End::Stopped,
                VisitEnd::TimedOut => End::TimedOut,
                VisitEnd::NotStarted => End::NotStarted,
            },
            answer: visited.answer,
            // The other computer ended it, not the user here.
            why: over.filter(|_| visited.end == VisitEnd::Stopped).or(visited.why),
            thread: visited.thread,
            thread_lost: visited.thread_lost,
            busy: visited.busy,
            tokens: visited.tokens,
        }
    }

    fn stop(&self, turn: &str) {
        self.board.stop_visit(turn);
    }

    fn make_branch(&self, workspace: &str, name: &str, repos: &[String]) -> Result<String> {
        self.team()?
            .make_branch(&self.team_host()?, workspace, name, repos, true)
    }

    fn begin_work(
        &self,
        turn: &str,
        workspace: &str,
        branch: &str,
        repos: &[String],
        write: bool,
    ) -> Result<Work, NoWork> {
        let failed = |error: anyhow::Error| NoWork::Failed(format!("{error:#}"));
        let (team, host) = (self.team().map_err(failed)?, self.team_host().map_err(failed)?);
        let work = team
            .begin_work(&host, workspace, branch, repos, write)
            .map_err(|no| match no {
                lanes::NoWork::Busy => NoWork::Busy,
                lanes::NoWork::Held => NoWork::Held,
                lanes::NoWork::Conflict => NoWork::Conflict,
                lanes::NoWork::Closed => NoWork::Closed,
                lanes::NoWork::Failed(why) => NoWork::Failed(why),
            })?;
        let copies = work.copies.iter().map(|copy| Copied {
            repo: copy.rid.clone(),
            path: copy.dir.clone(),
            moved: copy.moved,
            conflict: copy.conflict.clone().unwrap_or_default(),
        });
        let told = Work {
            copies: copies.collect(),
            cut: work.cut,
        };
        lock(&self.mate.works).insert(turn.to_string(), Held::Here(work));
        Ok(told)
    }

    fn begin_there(&self, turn: &str, workspace: &str, ask: &ThereAsk) -> Result<WorkThere, NoWork> {
        let space = self.team_made().and_then(|team| team.agent_space(workspace));
        let repos = space.map(|space| space.repos).unwrap_or_default();
        let name = |rid: &str| {
            let repo = repos.iter().find(|repo| repo.rid == rid);
            repo.map(|repo| repo.name.clone()).unwrap_or_default()
        };
        let (began, told) = self.begin_at(turn, workspace, ask, &name)?;
        lock(&self.mate.works).insert(turn.to_string(), Held::There(began));
        Ok(told)
    }

    fn end_work(&self, turn: &str, message: &str, well: bool) -> Vec<Sent> {
        let work = lock(&self.mate.works).remove(turn);
        let sent = match work {
            None => Vec::new(),
            Some(Held::Here(work)) => match (self.team(), self.team_host()) {
                (Ok(team), Ok(host)) => team.end_work(&host, work, message, None, well),
                _ => Vec::new(),
            },
            Some(Held::There(began)) => {
                let reach = self.reach().ok();
                reach
                    .map(|reach| reach.end(&began.work, message, well))
                    .unwrap_or_default()
            }
        };
        sent.into_iter().map(sent_of).collect()
    }

    fn open_pulls(&self, ask: &PullAsk) -> Pulled {
        let (Ok(team), Ok(host)) = (self.team(), self.team_host()) else {
            let closing = |repo: &String| (repo.clone(), "Argus is closing.".to_string());
            return Pulled {
                failed: ask.repos.iter().map(closing).collect(),
                ..Pulled::default()
            };
        };
        let (workspace, branch) = (&ask.workspace, &ask.branch);
        let pulled = team.open_pulls(&host, workspace, branch, &ask.repos, &ask.title, &ask.body, ask.draft);
        let opened = pulled.pulls.into_iter();
        Pulled {
            opened: opened.map(|(repo, pull)| (repo, pull.number)).collect(),
            failed: pulled.failed,
        }
    }

    fn post(&self, workspace: &str, text: &str, refs: PostRefs) -> Result<Posted> {
        let work = refs.work.into_iter().map(|work| WorkRef {
            repo: work.repo,
            head: work.head,
            files: work.files,
        });
        let pulls = refs.pulls.into_iter().map(|(repo, number)| PullRef { repo, number });
        let points = agents::AgentRefs {
            re: refs.re,
            lane: refs.branch,
            work: work.collect(),
            pulls: pulls.collect(),
        };
        let (seq, id) = self.team()?.agent_post(self, workspace, &refs.by, text, points)?;
        Ok(Posted { seq, id })
    }

    fn ended_early(&self, workspace: &str, branch: Option<&str>, changes: bool, there: Option<&str>) {
        if let Some(team) = self.team_made() {
            team.agent_ended_early(self, workspace, branch, changes, there);
        }
    }

    fn leave_conflict(&self, workspace: &str, branch: &str, repo: &str) {
        if let (Some(team), Ok(host)) = (self.team_made(), self.team_host()) {
            team.leave_conflict(&host, workspace, branch, repo);
        }
    }

    fn withhold(&self, text: &str) -> String {
        argus_index::withhold("answer.md", text).into_owned()
    }
}

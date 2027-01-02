//! The team workspace inside the daemon: [`argus_team::Team`] and what it needs here.
//!
//! The team is made at the first need and not before: when `team.json` says the link is
//! on as the daemon starts, or when the user's own computer calls the team API. Until
//! then there is no device key, no thread and no socket, and nothing a model reads or a
//! tool answers differs from a daemon without this module. With the team made and its
//! switch off the same holds: [`argus_team::Team`] gives no block and no note line then.
//!
//! The board and the team do not know each other. The daemon stands between them: it
//! hands the board's question for a turn to the team and the team's answer back, tells the
//! team what the board's runs do, and says which runs go on (the team tells the others).
//! Nothing that comes from a teammate's computer reaches the board any other way, and
//! nothing here starts a run. That a post can start one is the matter of the agent of the
//! workspaces ([`super::mate`]), whose worker starts together with the team.

use super::{lock, Daemon};
use anyhow::{anyhow, Context, Result};
use argus_board::{TeamAgent, TeamAsk, TeamBlock, TeamEvent, TeamRun};
use argus_store::GraphStore;
use argus_team::{Agent, Ask, Local, Run, RunEvent, Running, Team};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The two graph tools whose answer is about one file a teammate may have changed.
const NOTED_TOOLS: [&str; 2] = ["analyze_change_impact", "get_file_outline"];
/// The most `note:` lines of the team in front of one answer.
const NOTE_LINES: usize = 3;
/// The most names of one call that are looked up.
const NOTE_NAMES: usize = 8;
/// The record kind of an issue of the board, read for the branch of its worktree.
const ISSUE_RECORD: &str = "issue";

/// What the daemon keeps for the team.
#[derive(Default)]
pub(super) struct TeamSide {
    /// Made at the first need, see the module's text.
    team: OnceLock<Team>,
    /// Held while the team is made, so that one identity is made and not two.
    making: Mutex<()>,
    /// The runs of the board that go on, by project, from the board's own events.
    running: Mutex<Vec<(String, Running)>>,
}

fn agent_of(agent: TeamAgent) -> Agent {
    match agent {
        TeamAgent::Codex => Agent::Codex,
        TeamAgent::Claude => Agent::Claude,
        TeamAgent::Argus => Agent::Argus,
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn run_of(run: &TeamRun) -> Run {
    Run {
        project_id: run.project_id.clone(),
        issue: run.issue_number,
        branch: run.branch.clone(),
        agent: run.agent.map(agent_of),
        task: run.task.map(|task| (count(task.n), count(task.of))),
    }
}

/// The board's event as the team takes it.
fn event_of(event: &TeamEvent) -> RunEvent {
    match event {
        TeamEvent::RunStarted { run } => RunEvent::Started { run: run_of(run) },
        TeamEvent::TaskDone { run, files } => RunEvent::TaskDone {
            run: run_of(run),
            files: *files,
        },
        TeamEvent::RunEnded { run, files, ok, note } => RunEvent::Ended {
            run: run_of(run),
            files: *files,
            ok: *ok,
            note: note.clone(),
        },
    }
}

/// The names a graph tool call may mean a file by: every text among its arguments.
fn named_in(args: &Value) -> Vec<&str> {
    let Value::Object(args) = args else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for value in args.values() {
        match value {
            Value::String(name) => names.push(name.as_str()),
            Value::Array(list) => names.extend(list.iter().filter_map(Value::as_str)),
            _ => {}
        }
    }
    names.truncate(NOTE_NAMES);
    names
}

/// `name` as paths relative to the repository in `root`: as it is written, and from the
/// folder `cwd` the agent works in.
fn relative_to(root: &Path, cwd: Option<&Path>, name: &str) -> Vec<String> {
    let name = name.trim();
    let path = Path::new(name);
    let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
    if path.is_absolute() {
        let inside = path.strip_prefix(root).ok().map(Path::to_path_buf).or_else(|| {
            let root = root.canonicalize().ok()?;
            Some(path.strip_prefix(root).ok()?.to_path_buf())
        });
        return inside.iter().map(|rel| text(rel)).collect();
    }
    let name = name.strip_prefix("./").unwrap_or(name);
    let mut found = vec![name.to_string()];
    let below = cwd.and_then(|cwd| cwd.strip_prefix(root).ok());
    if let Some(below) = below.filter(|below| !below.as_os_str().is_empty()) {
        found.push(text(&below.join(name)));
    }
    found
}

impl Daemon {
    /// The team when it is made. Never makes it.
    pub(super) fn team_made(&self) -> Option<&Team> {
        self.team.team.get()
    }

    /// The team, made now when there is none yet: the identity of this computer is read
    /// or made, the stored workspaces are read and the worker starts. The link starts
    /// only when the user's switch is on.
    pub(super) fn team(&self) -> Result<&Team> {
        if let Some(team) = self.team_made() {
            return Ok(team);
        }
        let _making = lock(&self.team.making);
        if let Some(team) = self.team_made() {
            return Ok(team);
        }
        let host = self.team_host()?;
        let team = Team::with_options(&self.cfg.data_dir, self.cfg.team.clone())
            .context("The team link could not be set up on this computer")?;
        team.start(&host);
        let team = self.team.team.get_or_init(|| team);
        self.start_mate();
        Ok(team)
    }

    /// This daemon as the team sees it.
    pub(super) fn team_host(&self) -> Result<Arc<dyn argus_team::Host>> {
        let daemon = self.me.upgrade().ok_or_else(|| anyhow!("Argus is closing."))?;
        Ok(daemon)
    }

    /// As the daemon starts: a link the user had switched on listens again without
    /// waiting for the app. With the switch off, or with no `team.json`, nothing is made.
    pub(super) fn start_team(&self) {
        let on = match argus_team::TeamConfig::load(&self.cfg.data_dir) {
            Ok(config) => config.on,
            Err(_) => {
                eprintln!("argus: team: team.json could not be read, so the link stays off");
                false
            }
        };
        if on && self.team().is_err() {
            eprintln!("argus: team: the link could not be set up, so it stays off");
        }
    }

    /// Stop the link and the team's worker, for a daemon about to end. The others see
    /// this computer as away.
    pub(super) fn close_team(&self) {
        if let Some(team) = self.team_made() {
            team.close();
        }
    }

    /// One call of the team API (`team` and `team/...`), the calls about the agent among
    /// them, for the user of this computer only.
    pub(super) fn team_api(&self, call: &argus_projects::Call) -> Result<Value> {
        // Before anything is made: a caller on another machine gets nothing started.
        call.only_local()?;
        let team = match self.team() {
            Ok(team) => team,
            Err(error) => {
                // Damaged identity files shut every call out, also the one that makes new
                // ones. That call makes them here, and then goes on as it always does.
                let reset = call.method == "POST" && call.path.trim_end_matches('/') == "team/identity/reset";
                if !reset || argus_team::Identity::load(&self.cfg.data_dir).is_ok() {
                    return Err(error);
                }
                argus_team::Identity::reset(&self.cfg.data_dir)?;
                self.team()?
            }
        };
        self.workspace_api(team, call)
    }

    /// `"team"` of `GET status`: the switch, how many teammates are connected, how many
    /// computers wait for this computer's user to let them in, what else waits for the user,
    /// how many turns of the user's agent go on, and where the user was named last. It asks
    /// nothing of the disk.
    pub(super) fn team_status(&self) -> Value {
        let mut status = match self.team_made() {
            Some(team) => team.status(),
            None => json!({ "on": false, "online": 0, "joins": 0, "needs": 0, "working": 0, "named": {} }),
        };
        self.mate.add_counts(&mut status);
        status
    }

    /// Whether the link is switched on. False without a team.
    fn team_on(&self) -> Option<&Team> {
        self.team_made().filter(|team| team.status()["on"] == true)
    }

    /// The board asks what the team has for a turn the user started.
    pub(super) fn team_block(&self, ask: &TeamAsk) -> Option<TeamBlock> {
        let team = self.team_made()?;
        let block = team.team_block(
            self,
            &Ask {
                project_id: ask.project_id.clone(),
                branch: ask.branch.clone(),
                last_seq: ask.last_seq,
            },
        )?;
        Some(TeamBlock {
            sent: block.sent,
            text: block.text,
            count: block.count,
            seq: block.seq,
        })
    }

    /// A run of the board started, did a task or ended. Which runs go on is kept in any
    /// case, as it costs nothing and a link that is switched on later tells it right; the
    /// team hears of it only when it is made. What the agent wrote for the team is posted
    /// where the user let the agent of the workspace speak, and is a draft elsewhere.
    pub(super) fn team_event(&self, event: &TeamEvent) {
        let (run, ended) = match event {
            TeamEvent::RunStarted { run } => (run, false),
            TeamEvent::TaskDone { run, .. } => (run, false),
            TeamEvent::RunEnded { run, .. } => (run, true),
        };
        {
            let mut running = lock(&self.team.running);
            let same = |(project, one): &(String, Running)| *project == run.project_id && one.issue == run.issue_number;
            match (ended, run.agent) {
                (true, _) => running.retain(|one| !same(one)),
                (false, Some(agent)) if matches!(event, TeamEvent::RunStarted { .. }) => {
                    running.retain(|one| !same(one));
                    let (task, of) = run.task.map_or((0, 0), |task| (count(task.n), count(task.of)));
                    let one = Running {
                        issue: run.issue_number,
                        agent: agent_of(agent),
                        task,
                        of,
                    };
                    running.push((run.project_id.clone(), one));
                }
                // A model that is asked over an API works in no folder: the others are not told.
                (false, _) => {}
            }
        }
        let Some(team) = self.team_made() else { return };
        let mut event = event_of(event);
        if let RunEvent::Ended { run, note, .. } = &mut event {
            let posted = match (&note, run.agent) {
                (Some(note), Some(agent)) => self.post_board_note(team, &run.project_id, agent.id(), note),
                _ => false,
            };
            if posted {
                *note = None;
            }
        }
        team.run_event(self, &event);
    }

    /// `answer` of the graph tool `name` with the team's `note:` lines in front: one for
    /// each teammate that is online and has changed a file the call names, at most
    /// [`NOTE_LINES`], sorted, without a time. `answer` is given back as it is for another
    /// tool, with the link off, for a folder that is no checkout of a project, without a
    /// workspace for the project, and when no teammate has changed the file.
    ///
    /// The tools remember what they answered and say "as before" for the same answer.
    /// These lines are put in front after that, so they do not change what counts as the
    /// same.
    pub(super) fn with_team_notes(
        &self,
        root: &Path,
        cwd: Option<&Path>,
        name: &str,
        args: &Value,
        answer: String,
    ) -> String {
        if !NOTED_TOOLS.contains(&name) {
            return answer;
        }
        let Some(team) = self.team_on() else {
            return answer;
        };
        let names = named_in(args);
        if names.is_empty() {
            return answer;
        }
        let Some(project) = self.project_of(root) else {
            return answer;
        };
        let mut lines: Vec<String> = Vec::new();
        for name in names {
            for path in relative_to(root, cwd, name) {
                lines.extend(team.note_lines(&project.id, &path));
            }
        }
        lines.sort();
        lines.dedup();
        lines.truncate(NOTE_LINES);
        if lines.is_empty() {
            return answer;
        }
        format!("{}\n{answer}", lines.join("\n"))
    }
}

impl argus_team::Host for Daemon {
    fn store(&self) -> &dyn GraphStore {
        &self.usage
    }

    fn data_dir(&self) -> PathBuf {
        self.cfg.data_dir.clone()
    }

    fn now(&self) -> i64 {
        Daemon::now(self)
    }

    fn projects(&self) -> Vec<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.infos(ctx))
    }

    /// The checkouts of the project by their folder names, branches and changed file
    /// names, and the runs of the board that go on in it. No path of this computer, no
    /// title and no text is in it.
    fn presence(&self, project: &argus_projects::ProjectInfo) -> Local {
        let running = lock(&self.team.running);
        let running = running.iter().filter(|(id, _)| *id == project.id);
        Local {
            worktrees: argus_team::worktrees_of(project),
            running: running.map(|(_, one)| one.clone()).collect(),
        }
    }

    /// From the board's record of the issue. The board itself is not asked: this is
    /// called while the team holds its own state.
    fn issue_branch(&self, project_id: &str, issue_id: &str) -> Option<String> {
        let record = self.usage.get_record(ISSUE_RECORD, issue_id).ok()??;
        let issue: Value = serde_json::from_str(&record.data).ok()?;
        // The repository its work is in, where its project is a folder that holds it.
        let repository = issue["repository"].as_str().filter(|id| !id.is_empty());
        if repository.or_else(|| issue["project_id"].as_str())? != project_id {
            return None;
        }
        match issue["worktree"].as_str() {
            Some(_) => Some(issue["branch"].as_str()?.to_string()),
            None => Some(String::new()),
        }
    }

    /// The agent of a workspace, a run of the board or a chat, asked as
    /// [`Daemon::git_step`] asks before it changes a worktree.
    fn works_in(&self, folder: &Path) -> Option<String> {
        let chat = || self.with_projects(|projects, ctx| projects.chat_in(ctx, folder));
        let others = || (self.board.works_in(folder) || chat()).then(|| "an agent works there".to_string());
        self.mate.works_in(folder).or_else(others)
    }

    /// As in every answer of the graph: a secret value is not shown to a teammate either.
    fn mask(&self, path: &str, text: &str) -> String {
        argus_index::withhold(path, text).into_owned()
    }

    fn graph_tool(&self, folder: &Path, name: &str, args: &Value) -> Result<String, String> {
        self.graph_for_guest(folder, name, args)
    }

    fn runs_commands(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn run_command(&self, ask: &argus_team::CommandHere) -> Result<String, String> {
        let walls = super::own::walls_for(self, ask.folder, &[], ask.write, true)?;
        super::own::run_in(&walls, ask.folder, ask.args, ask.stop)
    }

    fn folder_gone(&self, folder: &Path) {
        self.forget_folder(folder);
    }

    fn gh(&self) -> Option<PathBuf> {
        argus_core::programs::find_program("gh")
    }

    fn person(&self) -> Option<String> {
        let mut git = std::process::Command::new("git");
        git.args(["config", "--get", "user.name"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        argus_core::programs::clean_env(&mut git);
        if let Some(home) = std::env::home_dir() {
            git.current_dir(home);
        }
        let printed = argus_core::process::spawn(&mut git).and_then(|git| git.wait_with_output());
        let printed = printed.ok().filter(|output| output.status.success())?.stdout;
        let name = String::from_utf8(printed).ok()?;
        name.split_whitespace().next().map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{only_the_user_asks, Config};
    use argus_projects::Call;

    fn daemon_in(dir: &Path) -> Arc<Daemon> {
        let mut cfg = Config::new(dir.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(dir.join("codex"));
        Daemon::open(cfg).unwrap()
    }

    fn run(agent: Option<TeamAgent>, task: Option<(usize, usize)>) -> TeamRun {
        TeamRun {
            project_id: "p1".into(),
            issue_number: 12,
            branch: "argus/12-cart".into(),
            agent,
            task: task.map(|(n, of)| argus_board::TeamTask { n, of }),
        }
    }

    #[test]
    fn a_caller_on_another_machine_gets_nothing_of_the_team_and_nothing_is_made_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        for (method, path) in [
            ("GET", "team"),
            ("POST", "team"),
            ("POST", "team/join"),
            ("POST", "team/workspaces"),
            ("GET", "team/workspaces/w_1"),
            ("GET", "team/workspaces/w_1/channel"),
            ("POST", "team/workspaces/w_1/shared/s_1/fetch"),
            ("POST", "team/workspaces/w_1/agent"),
            ("GET", "team/workspaces/w_1/agent/turns"),
            ("POST", "team/agents/stop"),
        ] {
            assert!(Team::handles(path) && only_the_user_asks(path), "{path}");
            let call = Call {
                method,
                path,
                query: "",
                body: &Value::Null,
                local: false,
            };
            let refused = daemon.team_api(&call).unwrap_err().to_string();
            assert!(
                refused.contains("only possible on the machine Argus runs on"),
                "{method} {path}: {refused}"
            );
        }
        assert!(daemon.team_made().is_none());
        assert!(!dir.path().join("data/team").exists() && !dir.path().join("data/team.json").exists());
        // The paths of the board and of a project are not the team's.
        assert!(!Team::handles("board") && !Team::handles("teams") && !only_the_user_asks("status"));
    }

    #[test]
    fn without_a_team_the_board_gets_no_block_and_a_tool_answer_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        let ask = TeamAsk {
            project_id: "p1".into(),
            issue_id: "i1".into(),
            issue_number: 12,
            branch: String::new(),
            last_seq: None,
        };
        assert_eq!(daemon.team_block(&ask), None);
        let answer = "cart.rs: 7 lines, 2 symbols\n".to_string();
        let args = json!({ "file": "cart.rs" });
        for tool in ["get_file_outline", "analyze_change_impact", "search_symbols"] {
            let same = daemon.with_team_notes(dir.path(), None, tool, &args, answer.clone());
            assert_eq!(same, answer, "{tool}");
        }
        assert_eq!(
            daemon.team_status(),
            json!({ "on": false, "online": 0, "joins": 0, "needs": 0, "working": 0, "named": {} })
        );

        // Which runs go on is known all the same, for a link that is switched on later.
        let project = argus_projects::ProjectInfo {
            id: "p1".into(),
            name: "cart-demo".into(),
            root: dir.path().join("nowhere"),
            git: false,
            default_branch: None,
            worktrees: Vec::new(),
        };
        let running = |daemon: &Daemon| argus_team::Host::presence(daemon, &project).running;
        assert_eq!(running(&daemon), []);
        daemon.team_event(&TeamEvent::RunStarted {
            run: run(Some(TeamAgent::Codex), Some((2, 5))),
        });
        let two_of_five = Running {
            issue: 12,
            agent: Agent::Codex,
            task: 2,
            of: 5,
        };
        assert_eq!(running(&daemon), std::slice::from_ref(&two_of_five));
        let done = TeamEvent::TaskDone {
            run: run(Some(TeamAgent::Codex), Some((2, 5))),
            files: 3,
        };
        daemon.team_event(&done);
        assert_eq!(
            running(&daemon),
            [two_of_five],
            "a task that is done is not the end of its run"
        );
        let other = argus_projects::ProjectInfo {
            id: "p2".into(),
            ..project.clone()
        };
        assert_eq!(
            argus_team::Host::presence(&*daemon, &other).running,
            [],
            "not in another project"
        );
        daemon.team_event(&TeamEvent::RunEnded {
            run: run(Some(TeamAgent::Codex), Some((2, 5))),
            files: 3,
            ok: true,
            note: Some("For nobody yet.".into()),
        });
        assert_eq!(running(&daemon), []);
        // A model that is asked over an API works in no folder.
        daemon.team_event(&TeamEvent::RunStarted { run: run(None, None) });
        assert_eq!(running(&daemon), []);
        // A run without tasks.
        daemon.team_event(&TeamEvent::RunStarted {
            run: run(Some(TeamAgent::Claude), None),
        });
        assert_eq!(
            (
                running(&daemon)[0].agent,
                running(&daemon)[0].task,
                running(&daemon)[0].of
            ),
            (Agent::Claude, 0, 0)
        );

        assert!(daemon.team_made().is_none(), "none of this made a team");
        assert!(!dir.path().join("data/team").exists() && !dir.path().join("data/team.json").exists());
    }

    /// A turn of a chat that goes on, as Codex writes it down.
    #[test]
    fn a_worktree_in_which_a_chat_works_is_told_as_such() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        let git = |folder: &Path, args: &[&str]| {
            let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
            let mut git = std::process::Command::new("git");
            let done = git.arg("-C").arg(folder).args(me).args(args).status();
            assert!(done.unwrap().success(), "git {args:?}");
        };
        let (repo, copy) = (dir.path().join("cart-demo"), dir.path().join("copy"));
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "First"]);
        git(&repo, &["worktree", "add", "-q", "--detach", copy.to_str().unwrap()]);
        let works_in = |folder: &Path| argus_team::Host::works_in(&*daemon, folder);
        assert_eq!((works_in(&repo), works_in(&copy)), (None, None));

        let sessions = dir.path().join("codex/sessions/2026/01/01");
        std::fs::create_dir_all(&sessions).unwrap();
        let id = "00000000-0000-0000-0000-000000000001";
        let lines = [
            json!({ "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta", "payload": {
                "id": id, "session_id": id, "timestamp": "2026-01-01T00:00:00.000Z", "cwd": copy,
                "originator": "argus", "source": "vscode", "cli_version": "0.160.0", "model_provider": "openai" } }),
            json!({ "timestamp": "2026-01-01T00:00:01.000Z", "type": "event_msg", "payload": { "type": "task_started" } }),
        ];
        let rollout = sessions.join(format!("rollout-2026-01-01T00-00-00-{id}.jsonl"));
        std::fs::write(&rollout, lines.map(|line| line.to_string() + "\n").concat()).unwrap();
        assert_eq!(works_in(&copy).as_deref(), Some("an agent works there"));
        assert_eq!(works_in(&repo), None, "nobody works in the other checkout");
    }

    #[test]
    fn the_branch_of_an_issue_comes_from_the_boards_record() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        let record = |id: &str, data: Value| argus_core::AppRecord {
            kind: ISSUE_RECORD.to_string(),
            id: id.to_string(),
            owner: "p1".to_string(),
            seq: 1,
            updated_at: 0,
            data: data.to_string(),
        };
        let records = [
            record("new", json!({ "project_id": "p1", "branch": "", "worktree": null })),
            record(
                "worked",
                json!({ "project_id": "p1", "branch": "argus/12-cart", "worktree": "/somewhere/12-cart" }),
            ),
            record(
                "inside",
                json!({ "project_id": "p1", "repository": "p3", "branch": "argus/3", "worktree": "/somewhere/3" }),
            ),
        ];
        daemon.usage.put_records(&records).unwrap();
        let branch = |project: &str, issue: &str| argus_team::Host::issue_branch(&*daemon, project, issue);
        assert_eq!(branch("p1", "new"), Some(String::new()), "no worktree yet");
        assert_eq!(branch("p1", "worked"), Some("argus/12-cart".to_string()));
        assert_eq!(branch("p2", "worked"), None, "an issue of another project");
        assert_eq!(branch("p1", "nope"), None);
        assert_eq!(branch("p3", "inside"), Some("argus/3".to_string()));
        assert_eq!(
            branch("p1", "inside"),
            None,
            "its work is in a repository of the project"
        );
    }

    #[test]
    fn the_names_of_a_call_are_its_texts_and_a_file_is_named_from_the_repository() {
        let args = json!({ "target": ["src/cart.rs", "total"], "file": "./src/a.rs", "budget": 900 });
        let mut names = named_in(&args);
        names.sort_unstable();
        assert_eq!(names, ["./src/a.rs", "src/cart.rs", "total"]);
        assert!(named_in(&json!("src/a.rs")).is_empty());
        let many: Vec<String> = (0..40).map(|n| format!("f{n}.rs")).collect();
        assert_eq!(named_in(&json!({ "files": many })).len(), NOTE_NAMES);

        let root = Path::new("/work/cart-demo");
        let of = |cwd: Option<&str>, name: &str| relative_to(root, cwd.map(Path::new), name);
        assert_eq!(of(None, "/work/cart-demo/src/a.rs"), ["src/a.rs"]);
        assert_eq!(of(None, "./src/a.rs"), ["src/a.rs"]);
        assert_eq!(of(Some("/work/cart-demo"), "src/a.rs"), ["src/a.rs"]);
        assert_eq!(of(Some("/work/cart-demo/src"), "a.rs"), ["a.rs", "src/a.rs"]);
        // A file of another folder is no file of this repository.
        assert!(of(None, "/work/other/src/a.rs").is_empty());
        assert_eq!(of(Some("/elsewhere"), "a.rs"), ["a.rs"]);
    }

    #[test]
    fn a_run_of_the_board_reaches_the_team_as_it_was() {
        let run = TeamRun {
            project_id: "p1".into(),
            issue_number: 12,
            branch: "argus/12-cart".into(),
            agent: Some(TeamAgent::Claude),
            task: Some(argus_board::TeamTask { n: 2, of: 5 }),
        };
        let ended = TeamEvent::RunEnded {
            run: run.clone(),
            files: 7,
            ok: true,
            note: Some("The cart total is in cents now.".into()),
        };
        let RunEvent::Ended {
            run: told,
            files,
            ok,
            note,
        } = event_of(&ended)
        else {
            panic!("an end is an end");
        };
        assert_eq!(
            (told.issue, told.branch.as_str(), told.agent),
            (12, "argus/12-cart", Some(Agent::Claude))
        );
        assert_eq!((told.task, files, ok), (Some((2, 5)), 7, true));
        assert_eq!(note.as_deref(), Some("The cart total is in cents now."));
        let api = TeamRun {
            agent: None,
            task: None,
            ..run
        };
        let RunEvent::Started { run: told } = event_of(&TeamEvent::RunStarted { run: api }) else {
            panic!("a start is a start");
        };
        assert_eq!((told.agent, told.task), (None, None));
    }
}

//! Review, the last line of its card: Commit, Push and Create pull request.
//!
//! - A step is there while there is something to do for it. The numbers are git's, from
//!   `GET projects/<id>/git`; a daemon before v0.5 has none, and the line is not there.
//! - GitHub is asked for the branch's pull request (`pr=1`, through `gh`) only while the page is shown:
//!   for another worktree, on ⌘R, after a step, and when the page is opened again.
//! - A step opens a sheet that says what git will do, on which branch, and what stays out. Only its
//!   button does something (`POST projects/<id>/git`). When git refuses, its words stand in the sheet.
//! - What was typed stays until the step was done, also when the sheet or the window is closed.
//!
//! Spec: DESIGN.md §4 (`git`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, AsyncApp, Context, Entity, FocusHandle, FontWeight, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, WeakEntity, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::{Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::Value;

use super::data::{ProjectData, Remote, get, get_slow, load, load_bytes, post_slow};
use super::style::{self, icons, sp};
use crate::api::board::{BoardResponse, Issue, board_path};
use crate::api::projects::{
    CodexSession, GitAction, GitDone, GitState, PullRequest, Worktree, git_action_path, git_path,
};
use crate::api::{ApiError, Client, OLDER_ENGINE};
use crate::log::info;
use crate::state::{AppState, ProjectTab, Section};
use crate::theme::{self, Palette};
use crate::ui::composer;
use crate::ui::transcript::sentence;
use crate::ui::widgets::{self, Tone, counted};

/// Files or commits a sheet names; the others are a number.
const NAMED: usize = 8;

/// How often a sheet looks whether its button can be pressed again.
const AGAIN: Duration = Duration::from_secs(3);
/// Seconds after which a chat without a sign of life is not at work for the daemon: its Codex may be gone.
const QUIET: i64 = 600;

const NO_GH: &str = "Install GitHub's gh command with brew install gh, then sign in with gh auth login.";
const NO_BRANCH: &str = "No branch is checked out here. To commit, make one in a terminal:";

/// What can be done with the work, each by a click of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    Commit,
    Push,
    PullRequest,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Commit => "Commit",
            Self::Push => "Push",
            Self::PullRequest => "Create pull request",
        }
    }

    /// The daemon's word for it.
    fn action(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Push => "push",
            Self::PullRequest => "pr",
        }
    }
}

/// What GitHub says of the branch.
#[derive(Debug, Clone, PartialEq)]
enum GitHub {
    /// It has not answered yet.
    Asked,
    /// The pull request of the branch, when it has one.
    Known(Option<PullRequest>),
    /// Why it cannot be asked.
    No(String),
}

/// A button of the line, and why it does nothing now.
#[derive(Debug, Clone, PartialEq)]
struct Offer {
    step: Step,
    off: Option<String>,
}

/// The words of a sheet.
#[derive(Debug, Clone, Default, PartialEq)]
struct Words {
    /// Of a pull request.
    title: String,
    /// The message of a commit, or the description of a pull request.
    text: String,
    draft: bool,
}

/// What was typed for a step in a folder and not used yet. The app has it, as a sheet goes when it is
/// closed, and all of them with the window.
#[derive(Default)]
struct Written(HashMap<(String, Step), Words>);

impl Global for Written {}

impl Written {
    /// The words a sheet began with are not kept: they are made anew from what is known then.
    fn keep(&mut self, at: (String, Step), words: Words, first: &Words) {
        let typed = (&words.title, &words.text) != (&first.title, &first.text);
        let empty = words.title.trim().is_empty() && words.text.trim().is_empty();
        if typed && !empty {
            self.0.insert(at, words);
        } else {
            self.0.remove(&at);
        }
    }
}

/// Where git pushes the branch to: the one of the same name on its remote.
fn target(state: &GitState) -> Option<String> {
    let GitState { branch, remote, .. } = state;
    if branch.is_empty() || remote.is_empty() {
        return None;
    }
    // Git's settings can have an address in place of a name.
    Some(match remote.contains(['/', ':']) {
        true => format!("{branch} at {remote}"),
        false => format!("{remote}/{branch}"),
    })
}

/// The branch can have a pull request: it is not the default one, and has commits of its own.
fn for_a_pull_request(state: &GitState) -> bool {
    let other = !state.default_branch.is_empty() && state.branch != state.default_branch;
    other && state.ahead > 0 && target(state).is_some()
}

/// The steps there is something to do for.
fn offers(state: &GitState, github: &GitHub) -> Vec<Offer> {
    let mut offers = Vec::new();
    let mut offer = |step, off| offers.push(Offer { step, off });
    // A commit without a branch is lost with the next checkout.
    if state.branch.is_empty() {
        return offers;
    }
    if state.changed > 0 {
        offer(Step::Commit, None);
    }
    if state.unpushed > 0 && target(state).is_some() {
        offer(Step::Push, None);
    }
    if for_a_pull_request(state) {
        match github {
            GitHub::Asked => {}
            GitHub::Known(Some(pr)) if pr.is_open() => {}
            GitHub::Known(_) => offer(Step::PullRequest, None),
            GitHub::No(why) => offer(Step::PullRequest, Some(why.clone())),
        }
    }
    offers
}

/// What git says that no button tells, while there is work it is about.
fn trouble(state: &GitState) -> Option<String> {
    let work = state.changed > 0 || state.ahead > 0 || state.unpushed > 0;
    let known = !state.branch.is_empty();
    ((work || !known) && !state.error.is_empty()).then(|| sentence(&state.error))
}

/// Files that a commit would take. `None` when git could not look at the folder.
fn uncommitted(state: &GitState) -> Option<i64> {
    let looked = !state.branch.is_empty() || state.error.is_empty();
    looked.then_some(state.changed)
}

/// What a step does, sentence by sentence.
fn what(step: Step, state: &GitState) -> Vec<String> {
    let to = target(state).unwrap_or_else(|| "its remote".into());
    let new = state.upstream.is_empty();
    let commits = match state.unpushed {
        0 => "the branch".to_string(),
        n => counted(n, "commit"),
    };
    let left_out = |one: &str, many: &str| match state.changed {
        0 => None,
        1 => Some(format!("1 changed file is not committed and {one}.")),
        n => Some(format!("{} are not committed and {many}.", counted(n, "changed file"))),
    };
    let does = match step {
        Step::Commit => {
            let files = match state.changed {
                1 => "adds the changed file and commits it".to_string(),
                n => format!("adds all {} and commits them", counted(n, "changed file")),
            };
            format!("Git {files}, as in a terminal: under your name, with your hooks and signing. Nothing is pushed.")
        }
        Step::Push => format!(
            "Git pushes {commits} to {to}{}, as in a terminal. It is never forced: when the remote has commits that \
             are not here, git refuses.",
            if new { ", a new branch there" } else { "" }
        ),
        Step::PullRequest => format!(
            "GitHub's gh command opens a pull request into {}, under your GitHub name.",
            state.default_branch
        ),
    };
    let first = (step == Step::PullRequest && (state.unpushed > 0 || new))
        .then(|| format!("Before that, git pushes {commits} to {to}, never forced."));
    let rest = match step {
        Step::Commit => None,
        Step::Push => left_out("stays here", "stay here"),
        Step::PullRequest => left_out("will not be in it", "will not be in it"),
    };
    [Some(does), first, rest].into_iter().flatten().collect()
}

/// What the button of the sheet says.
fn do_it(step: Step, state: &GitState) -> String {
    match step {
        Step::Commit => format!("Commit {}", counted(state.changed, "file")),
        Step::Push => format!("Push {}", counted(state.unpushed, "commit")),
        Step::PullRequest => step.name().into(),
    }
}

/// What goes into a step, by name: files, or the subjects of commits, and how many there are.
fn goes(step: Step, state: &GitState, tree: Option<&Worktree>, commits: &[String]) -> (Vec<String>, usize) {
    let (names, count) = match (step, tree) {
        // The list of a worktree has a new folder as one line, so its lines are counted, not the files.
        (Step::Commit, Some(tree)) if state.files.is_empty() => (&tree.changed_files[..], tree.dirty),
        (Step::Commit, _) => (&state.files[..], state.changed),
        // Which of the branch's commits the remote has is not known, only how many it misses.
        (Step::Push, _) if state.unpushed != state.ahead => (&[][..], state.unpushed),
        (Step::Push, _) => (commits, state.unpushed),
        (Step::PullRequest, _) => (commits, state.ahead),
    };
    let count = count.max(0) as usize;
    (names.iter().take(count.min(NAMED)).cloned().collect(), count)
}

/// The sessions that ran in a folder, the newest first.
fn sessions_in<'a>(sessions: &'a [CodexSession], folder: &str) -> Vec<&'a CodexSession> {
    let here = |s: &&CodexSession| !s.background && s.worktree.as_deref().unwrap_or(&s.cwd) == folder;
    let mut found: Vec<&CodexSession> = sessions.iter().filter(here).collect();
    found.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    found
}

/// What the work in a folder is called: the title of its issue, else of the newest chat there that
/// went on after `since`. Empty when neither is known.
fn title_of_work(issues: &[Issue], sessions: &[CodexSession], project: &str, folder: &str, since: i64) -> String {
    let its = |i: &&Issue| i.project_id == project && i.worktree.as_deref() == Some(folder);
    let issue = issues.iter().filter(its).max_by_key(|i| i.updated_at);
    let session = || {
        sessions_in(sessions, folder)
            .into_iter()
            .next()
            .filter(|s| s.updated_at >= since)
    };
    let title = match issue {
        Some(issue) => issue.title.as_str(),
        None => session().map_or("", |s| s.title.as_str()),
    };
    widgets::task_name(title)
}

/// Who works in the folder of a sheet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum AtWork {
    #[default]
    Nobody,
    /// A run or a chat that Argus started, and what the sheet says of it. The daemon does no step
    /// next to it.
    Argus(&'static str),
    /// A Codex in a terminal or in another app.
    Codex,
}

fn at_work(issues: &[Issue], sessions: &[CodexSession], project: &str, folder: &str, now: i64) -> AtWork {
    let writes = |i: &Issue| i.is_running() && i.run.mode.as_deref() == Some("work");
    let here = |i: &Issue| i.project_id == project && i.worktree.as_deref() == Some(folder);
    if issues.iter().any(|i| writes(i) && here(i)) {
        return AtWork::Argus("The Board has a run at work in this folder: wait until it is done, or stop it first.");
    }
    let working = |s: &&CodexSession| matches!(s.status.as_str(), "running" | "waiting");
    let sessions: Vec<&CodexSession> = sessions_in(sessions, folder).into_iter().filter(working).collect();
    let alive = |s: &&CodexSession| s.status == "running" || now - s.updated_at <= QUIET;
    if sessions.iter().any(|s| s.client == "argus" && alive(s)) {
        return AtWork::Argus("A chat is at work in this folder: wait until it is done, or stop it first.");
    }
    match sessions.is_empty() {
        true => AtWork::Nobody,
        false => AtWork::Codex,
    }
}

/// Does a step, if the folder is still on the branch that the sheet named.
fn act(client: &Client, project: &str, branch: &str, action: &GitAction) -> Result<GitDone, String> {
    let said = |error: ApiError| error.to_string();
    let now: GitState = get(client, &git_path(project, &action.worktree, false)).map_err(said)?;
    if now.branch != branch {
        let on = if now.branch.is_empty() {
            "no branch"
        } else {
            &now.branch
        };
        return Err(format!("The folder is on {on} now, not on {branch}. Nothing was done."));
    }
    let body = serde_json::to_value(action).map_err(|e| e.to_string())?;
    post_slow(client, &git_action_path(project), &body).map_err(said)
}

/// How far the work in the shown worktree got, and the steps that take it further.
pub struct GitView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    project: Option<SharedString>,
    /// The worktree as it was when git was asked.
    worktree: Option<Worktree>,
    /// Subjects of the commits the default branch does not have, the newest first.
    commits: Vec<String>,
    /// What git says.
    local: Remote<GitState>,
    /// The same with the branch's pull request, for which GitHub is asked.
    github: Remote<GitState>,
    /// What git had to say when GitHub was asked: the answer has it again, and it is not GitHub's word.
    known: String,
    board: Remote<BoardResponse>,
    /// The page is on the screen.
    shown: bool,
    refreshes: u32,
    /// The step that runs, and its worktree.
    busy: Option<(Step, String)>,
    _subscriptions: Vec<Subscription>,
}

impl GitView {
    pub fn new(state: Entity<AppState>, data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            refreshes: state.read(cx).refreshes,
            state,
            data,
            project: None,
            worktree: None,
            commits: Vec::new(),
            local: Remote::default(),
            github: Remote::default(),
            known: String::new(),
            board: Remote::default(),
            shown: false,
            busy: None,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Follows the page, which is shown or not, and ⌘R.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let place = &state.place;
        let shown = state.main_window_visible
            && place.section == Section::Projects
            && place.project_tab == ProjectTab::Review
            && place.session.is_none();
        let asked = state.refreshes;
        let again = std::mem::replace(&mut self.refreshes, asked) != asked;
        let back = shown && !self.shown;
        self.shown = shown;
        if shown && (back || again) {
            self.reload(cx);
        }
    }

    /// Shows the line of another worktree, or of the same one after it changed.
    pub fn show(&mut self, project: Option<SharedString>, worktree: Option<&Worktree>, cx: &mut Context<Self>) {
        if self.project == project && self.worktree.as_ref() == worktree {
            return;
        }
        let path = |w: Option<&Worktree>| w.map(|w| w.path.clone());
        let same = self.project == project && path(self.worktree.as_ref()) == path(worktree);
        self.project = project;
        self.worktree = worktree.cloned();
        if !same {
            self.commits.clear();
            self.local.clear();
            self.github.clear();
        }
        self.ask_git(cx);
        cx.notify();
    }

    /// Files that a commit would take, once git has said so.
    pub fn uncommitted(&self) -> Option<i64> {
        self.local.value.as_deref().and_then(uncommitted)
    }

    /// The commits of the review.
    pub fn set_commits(&mut self, subjects: Vec<String>) {
        self.commits = subjects;
    }

    /// Asks git and GitHub again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.ask_git(cx);
        self.ask_github(cx);
    }

    /// Asks what changed in the folder, and who works there.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        self.ask_git(cx);
        self.data.update(cx, |data, cx| data.reload(cx));
    }

    fn at(&self) -> Option<(SharedString, String)> {
        Some((self.project.clone()?, self.worktree.as_ref()?.path.clone()))
    }

    fn ask_git(&mut self, cx: &mut Context<Self>) {
        let Some((project, folder)) = self.at().filter(|_| self.shown) else {
            return;
        };
        let client = self.state.read(cx).client();
        let path = git_path(&project, &folder, false);
        load(self, cx, client.clone(), path, |v| &mut v.local, Self::on_git);
        load(self, cx, client, board_path().into(), |v| &mut v.board, |_, _| {});
    }

    /// The first answer for a branch says whether it can have a pull request.
    fn on_git(&mut self, cx: &mut Context<Self>) {
        let same = |known: &GitState| Some(&known.branch) == self.local.value.as_ref().map(|s| &s.branch);
        if !self.github.value.as_deref().is_some_and(same) {
            self.ask_github(cx);
        }
    }

    fn ask_github(&mut self, cx: &mut Context<Self>) {
        let (Some((project, folder)), Some(state)) = (self.at().filter(|_| self.shown), self.local.value.clone())
        else {
            return;
        };
        if !state.gh || !for_a_pull_request(&state) {
            return;
        }
        self.known = state.error.clone();
        let client = self.state.read(cx).client();
        let path = git_path(&project, &folder, true);
        let ask = {
            let path = path.clone();
            move || get_slow::<Value>(&client, &path).map(|answer| answer.to_string().into_bytes())
        };
        load_bytes(self, cx, path, ask, |v| &mut v.github, |_, _| {});
    }

    /// What GitHub said of the branch that is checked out now.
    fn on_github(&self, state: &GitState) -> GitHub {
        if !state.gh {
            return GitHub::No(NO_GH.into());
        }
        match (&self.github.value, &self.github.error) {
            (_, Some(error)) => GitHub::No(error.to_string()),
            (Some(told), _) if told.branch != state.branch => GitHub::Asked,
            (Some(told), _) if told.error.is_empty() || told.error == self.known => GitHub::Known(told.pr.clone()),
            (Some(told), _) => GitHub::No(sentence(&told.error)),
            (None, None) => GitHub::Asked,
        }
    }

    fn sessions<'a>(&self, cx: &'a gpui::App) -> &'a [CodexSession] {
        let detail = self.data.read(cx).detail.value.as_ref();
        detail.map_or(&[], |d| &d.sessions)
    }

    fn issues(&self) -> &[Issue] {
        self.board.value.as_ref().map_or(&[], |b| &b.issues)
    }

    /// Who works in a folder of the shown project.
    fn at_work(&self, folder: &str, cx: &gpui::App) -> AtWork {
        let project = self.project.as_deref().unwrap_or_default();
        at_work(self.issues(), self.sessions(cx), project, folder, widgets::unix_now())
    }

    /// The first words of a sheet: the message of a commit, or the title of a pull request.
    fn first_words(&self, step: Step, state: &GitState, cx: &gpui::App) -> String {
        let Some((project, folder)) = self.at() else {
            return String::new();
        };
        // One commit says itself what the branch is about.
        if let (Step::PullRequest, 1, [only]) = (step, state.ahead, self.commits.as_slice()) {
            return only.clone();
        }
        let branches = self.data.read(cx).detail.value.iter().flat_map(|d| &d.branches);
        let last_commit = branches.filter(|b| !b.remote && b.name == state.branch);
        // A chat that ended before the last commit is not about what no commit has yet.
        let since = match step {
            Step::Commit => last_commit.map(|b| b.last_commit_at).max().unwrap_or(0),
            _ => 0,
        };
        title_of_work(self.issues(), self.sessions(cx), &project, &folder, since)
    }

    /// Opens the sheet of a step. What it says is asked for once more, as minutes may have passed.
    fn open(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(state), Some((_, folder))) = (self.local.value.clone(), self.at()) else {
            return;
        };
        let words = self.first_words(step, &state, cx);
        self.look_again(cx);
        let git = cx.entity();
        let sheet = cx.new(|cx| Sheet::new(git, step, folder, words, window, cx));
        let form = sheet.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            dialog
                .title(step.name())
                .w(px(600.))
                .content(move |content, _, _| content.child(form.clone()))
        });
        sheet.update(cx, |sheet, cx| {
            sheet.dialog = Some(dialog);
            match step {
                Step::Commit => sheet.text.update(cx, |input, cx| input.focus(window, cx)),
                // It has nothing to write. Without this Return would be Cancel.
                Step::Push => window.focus(&sheet.main, cx),
                Step::PullRequest => sheet.title.update(cx, |input, cx| input.focus(window, cx)),
            }
        });
    }

    /// Does what the sheet says, if no other step runs. It goes on when the sheet is closed meanwhile.
    fn run(
        &mut self,
        step: Step,
        branch: String,
        action: GitAction,
        sheet: WeakEntity<Sheet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((project, _)) = self.at().filter(|_| self.busy.is_none()) else {
            return false;
        };
        self.busy = Some((step, action.worktree.clone()));
        cx.notify();
        let at = (action.worktree.clone(), step);
        let state = self.state.clone();
        let client = state.read(cx).client();
        let task = cx.background_spawn(async move { act(&client, &project, &branch, &action) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            if result.is_ok() {
                AsyncApp::update(cx, |cx| cx.default_global::<Written>().0.remove(&at));
            }
            let (text, tone) = news(&result);
            let shown = this.update_in(cx, |this, window, cx| this.done(step, result, &sheet, window, cx));
            // The window was closed meanwhile: it is said there when it is open again.
            if shown.is_err() {
                state.update(cx, |s, cx| s.say(text, tone, cx));
            }
        })
        .detach();
        true
    }

    fn done(
        &mut self,
        step: Step,
        result: Result<GitDone, String>,
        sheet: &WeakEntity<Sheet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = None;
        // Also after a failure: the push before a pull request may have been done.
        self.reload(cx);
        self.data.update(cx, |data, cx| data.reload(cx));
        // One that is just closing is not read any more.
        let open = sheet.upgrade().filter(|_| window.has_active_dialog(cx));
        let how = if result.is_ok() { "done" } else { "failed" };
        info!("projects: {} {how}", step.action());
        let (text, tone) = news(&result);
        match open {
            Some(sheet) if result.is_err() => sheet.update(cx, |sheet, _| {
                sheet.sent = false;
                sheet.error = Some(text.into());
            }),
            open => {
                if let Some(dialog) = open.and_then(|sheet| sheet.read(cx).dialog) {
                    window.close_dialog_by_id(dialog, cx);
                }
                self.state.update(cx, |s, cx| s.say(text, tone, cx));
            }
        }
        cx.notify();
    }

    fn button(&self, offer: Offer, cx: &mut Context<Self>) -> Button {
        let step = offer.step;
        let folder = self.worktree.as_ref().map(|w| w.path.as_str());
        let runs = |(busy, at): &(Step, String)| *busy == step && Some(at.as_str()) == folder;
        Button::new(step.action())
            .label(step.name())
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(self.busy.as_ref().is_some_and(runs))
            .disabled(offer.off.is_some() || self.busy.is_some())
            .when_some(offer.off, |b, why| b.tooltip(widgets::folded(&why)))
            .on_click(cx.listener(move |this, _, window, cx| this.open(step, window, cx)))
    }
}

/// What is said when a step is over.
fn news(result: &Result<GitDone, String>) -> (String, Tone) {
    match result {
        Ok(done) if done.text.is_empty() => ("Done.".into(), Tone::Ok),
        Ok(done) => (done.text.clone(), Tone::Ok),
        Err(why) => (sentence(why), Tone::Bad),
    }
}

/// "Pull request #12", with what became of it when it is not open any more. A click opens it.
fn link(pr: &PullRequest) -> Button {
    let state = if pr.is_open() {
        String::new()
    } else {
        format!(", {}", pr.state.to_lowercase())
    };
    let url = pr.url.clone();
    Button::new("review-pr")
        .label(format!("Pull request #{}{state}", pr.number))
        .icon(IconName::ExternalLink)
        .ghost()
        .small()
        .rounded(theme::RADIUS_BUTTON)
        .when(!pr.title.is_empty(), |b| b.tooltip(widgets::folded(&pr.title)))
        .disabled(!url.starts_with("https://"))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

fn quiet(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .min_w_0()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text.into())
        .into_any_element()
}

impl Render for GitView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let line = h_flex().w_full().flex_wrap().gap(theme::SM).pt(sp::S4);
        let Some(state) = self.local.value.clone() else {
            // Nothing to say about a daemon that has no answer yet.
            let error = self.local.error.clone().filter(|e| e.as_ref() != OLDER_ENGINE);
            return match error {
                Some(error) => line.child(quiet(error, &p)).into_any_element(),
                None => div().into_any_element(),
            };
        };
        let github = self.on_github(&state);
        let mut parts: Vec<AnyElement> = offers(&state, &github)
            .into_iter()
            .map(|offer| self.button(offer, cx).into_any_element())
            .collect();
        match &github {
            // Alone in the line, its icon stands under the text above, not its edge.
            GitHub::Known(Some(pr)) => {
                let alone = parts.is_empty();
                parts.push(link(pr).when(alone, |b| b.ml(-sp::S4)).into_any_element());
            }
            GitHub::Asked if for_a_pull_request(&state) => parts.push(quiet("Asking GitHub for its pull request", &p)),
            _ => {}
        }
        if let Some(trouble) = trouble(&state) {
            parts.push(quiet(trouble, &p));
        } else if state.branch.is_empty() && state.changed > 0 {
            parts.push(quiet(NO_BRANCH, &p));
            parts.push(widgets::mono("git switch -c my-branch", cx).into_any_element());
        }
        if parts.is_empty() {
            return div().into_any_element();
        }
        line.children(parts).into_any_element()
    }
}

/// What a sheet says of its step.
#[derive(Clone, Default)]
struct Facts {
    state: Option<Arc<GitState>>,
    /// The step is still there to do.
    offered: bool,
    at_work: AtWork,
    goes: (Vec<String>, usize),
}

/// The sheet of a step: what will happen, the words that go with it, and the button that does it.
struct Sheet {
    git: Entity<GitView>,
    step: Step,
    /// The worktree it was opened for.
    folder: String,
    facts: Facts,
    /// The button was pressed. The sheet keeps the words that were agreed to while git works, and while
    /// it closes; only a failure has it look again.
    sent: bool,
    /// The words it would begin with now, if nothing was typed before.
    first: Words,
    title: Entity<InputState>,
    text: Entity<TextareaState>,
    draft: bool,
    /// Why the last try failed, in git's words.
    error: Option<SharedString>,
    dialog: Option<DialogId>,
    /// The button that does the step.
    main: FocusHandle,
    _again: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Sheet {
    fn new(
        git: Entity<GitView>,
        step: Step,
        folder: String,
        words: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut first = Words::default();
        let hint = match step {
            Step::Commit => {
                first.text = words;
                "What changed, and why"
            }
            Step::Push => "",
            Step::PullRequest => {
                first.title = words;
                "What it does and how it was tested. It can stay empty."
            }
        };
        let written = cx.default_global::<Written>().0.get(&(folder.clone(), step)).cloned();
        let words = written.unwrap_or_else(|| first.clone());
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        title.update(cx, |input, cx| input.set_value(words.title, window, cx));
        let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8).placeholder(hint));
        composer::put(&text, words.text, window, cx);
        let subscriptions = vec![
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.observe(&title, |_, _, cx| cx.notify()),
            cx.observe(&text, |_, _, cx| cx.notify()),
            cx.observe_self(Self::keep),
        ];
        Self {
            git,
            step,
            folder,
            facts: Facts::default(),
            sent: false,
            first,
            title,
            text,
            draft: words.draft,
            error: None,
            dialog: None,
            main: cx.focus_handle(),
            _again: Self::ask_again(cx),
            _subscriptions: subscriptions,
        }
    }

    /// Leaves what is typed with the app. What was sent is there already, until git is done with it.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if self.sent {
            return;
        }
        let words = Words {
            title: self.title.read(cx).value().to_string(),
            text: self.text.read(cx).value().to_string(),
            draft: self.draft,
        };
        let at = (self.folder.clone(), self.step);
        cx.default_global::<Written>().keep(at, words, &self.first);
    }

    /// Looks again while a run or a chat of Argus holds the button back, so that it comes back by itself.
    fn ask_again(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                let alive = this.update(cx, |this, cx| {
                    let git = this.git.read(cx);
                    if git.shown && matches!(git.at_work(&this.folder, cx), AtWork::Argus(_)) {
                        this.git.update(cx, |git, cx| git.look_again(cx));
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
    }

    /// What git says now of the folder and the step.
    fn look(&self, cx: &gpui::App) -> Facts {
        let git = self.git.read(cx);
        let here = git.at().is_some_and(|(_, folder)| folder == self.folder);
        let Some(state) = git.local.value.clone().filter(|_| here) else {
            return Facts::default();
        };
        // When GitHub cannot be asked, a try says why in its own words.
        let mut offered = offers(&state, &git.on_github(&state)).into_iter();
        Facts {
            offered: offered.any(|offer| offer.step == self.step),
            at_work: git.at_work(&self.folder, cx),
            goes: goes(self.step, &state, git.worktree.as_ref(), &git.commits),
            state: Some(state),
        }
    }

    /// What was written, as the daemon takes it. `None` while the first words are missing.
    fn action(&self, cx: &gpui::App) -> Option<GitAction> {
        let title = self.title.read(cx).value().trim().to_string();
        let text = self.text.read(cx).value().trim().to_string();
        let action = GitAction {
            worktree: self.folder.clone(),
            action: self.step.action(),
            ..Default::default()
        };
        match self.step {
            Step::Commit => (!text.is_empty()).then_some(GitAction {
                message: text,
                ..action
            }),
            Step::Push => Some(action),
            Step::PullRequest => (!title.is_empty()).then_some(GitAction {
                title,
                body: text,
                draft: self.draft,
                ..action
            }),
        }
    }

    fn submit(&mut self, branch: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.action(cx) else { return };
        self.error = None;
        let (step, sheet) = (self.step, cx.weak_entity());
        self.sent = self
            .git
            .update(cx, |git, cx| git.run(step, branch, action, sheet, window, cx));
        cx.notify();
    }
}

/// The branch, never cut short, and the folder under it; that it is the default branch is said in words.
fn place(state: &GitState, folder: &str, p: &Palette) -> AnyElement {
    let default = !state.branch.is_empty() && state.branch == state.default_branch;
    let branch = h_flex()
        .gap(theme::SM)
        .child(icons::git_branch().size(style::ICON).flex_none().text_color(p.dim))
        .child(
            div()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(state.branch.clone()),
        )
        .when(default, |s| {
            s.child(
                h_flex()
                    .flex_none()
                    .gap(sp::S2)
                    .text_size(theme::CAPTION)
                    .text_color(p.warn)
                    .child(icons::alert().size(style::ICON_DENSE))
                    .child("the default branch"),
            )
        });
    v_flex()
        .gap(sp::S1)
        .child(branch)
        .child(
            div()
                .pl(style::ICON + theme::SM)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(style::tilde(folder)),
        )
        .into_any_element()
}

/// The names of what goes into the step, in a small box.
fn names(step: Step, (names, count): (Vec<String>, usize), p: &Palette, cx: &gpui::App) -> AnyElement {
    let more = count.saturating_sub(names.len());
    v_flex()
        .px(theme::MD)
        .py(theme::SM)
        .gap(sp::S1)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .text_size(theme::CAPTION)
        .children(names.into_iter().enumerate().map(|(ix, name)| {
            let row = if step == Step::Commit {
                style::file_name(&name, p)
                    .font_family(theme::mono(cx))
                    .text_size(theme::MONO)
            } else {
                div().min_w_0().truncate().child(name.clone())
            };
            row.id(("git-name", ix)).w_full().tooltip(widgets::wide_tip(name))
        }))
        .when(more > 0, |s| {
            s.child(
                div()
                    .text_color(p.dim)
                    .child(format!("and {} more", widgets::n(more as i64))),
            )
        })
        .into_any_element()
}

impl Render for Sheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let step = self.step;
        if !self.sent {
            self.facts = self.look(cx);
        }
        let busy = self.sent || self.git.read(cx).busy.is_some();
        let Facts {
            state,
            offered,
            at_work,
            goes,
        } = self.facts.clone();
        let mut lines = Vec::new();
        if let Some(state) = state.as_deref().filter(|_| offered) {
            lines.extend(what(step, state).into_iter().map(|line| div().child(line)));
            let line = match at_work {
                AtWork::Argus(line) => Some(line),
                AtWork::Codex if step == Step::Commit => {
                    Some("Codex is at work in this folder: what it has not finished goes in too.")
                }
                _ => None,
            };
            lines.extend(line.map(|line| div().text_color(p.warn).child(line)));
        } else {
            let line = "There is nothing left to do: the folder has changed since this was opened.";
            lines.push(div().text_color(p.warn).child(line));
        }
        let branch = state.as_ref().map(|s| s.branch.clone()).unwrap_or_default();
        let label = match state.as_deref().filter(|_| offered) {
            Some(state) => do_it(step, state),
            None => step.name().into(),
        };
        let can = offered && !matches!(at_work, AtWork::Argus(_)) && self.action(cx).is_some();
        let buttons = h_flex()
            .gap(theme::SM)
            .when(step == Step::PullRequest, |s| {
                s.child(
                    Checkbox::new("git-draft")
                        .label("Draft")
                        .checked(self.draft)
                        .on_click(cx.listener(|this, draft: &bool, _, cx| {
                            this.draft = *draft;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("git-cancel")
                    .label(if busy { "Close" } else { "Cancel" })
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("git-do")
                    .track_focus(&self.main)
                    .label(label)
                    .primary()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(busy)
                    .disabled(!can || busy)
                    .on_click(cx.listener(move |this, _, window, cx| this.submit(branch.clone(), window, cx))),
            );
        v_flex()
            .gap(theme::MD)
            .children(state.map(|state| place(&state, &self.folder, &p)))
            .child(
                v_flex()
                    .gap(sp::S2)
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .children(lines),
            )
            .when(offered && !goes.0.is_empty(), |s| s.child(names(step, goes, &p, cx)))
            .when(step == Step::PullRequest, |s| s.child(Input::new(&self.title)))
            .when(step != Step::Push, |s| s.child(Textarea::new(&self.text)))
            .children(self.error.clone().map(|error| {
                div()
                    .id("git-error")
                    // A push has no fields that need the room.
                    .max_h(px(if step == Step::Push { 240. } else { 140. }))
                    .overflow_y_scroll()
                    .px(theme::MD)
                    .py(theme::SM)
                    .rounded(theme::RADIUS_ROW)
                    .border_1()
                    .border_color(style::alpha(p.bad, 0.6))
                    .child(widgets::mono(error, cx).text_color(p.bad))
            }))
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::sync::mpsc;

    use super::*;

    fn state() -> GitState {
        GitState {
            branch: "argus/fix".into(),
            default_branch: "main".into(),
            changed: 3,
            ahead: 2,
            unpushed: 2,
            remote: "origin".into(),
            gh: true,
            ..Default::default()
        }
    }

    fn pull_request(state: &str) -> PullRequest {
        PullRequest {
            number: 12,
            state: state.into(),
            ..Default::default()
        }
    }

    /// The steps that are offered, with a question mark behind those that cannot be done now.
    fn offered(state: &GitState, github: GitHub) -> String {
        let word = |o: Offer| format!("{}{}", o.step.action(), if o.off.is_some() { "?" } else { "" });
        offers(state, &github)
            .into_iter()
            .map(word)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn what_was_typed_waits_for_its_step() {
        let words = |title: &str, text: &str| Words {
            title: title.into(),
            text: text.into(),
            draft: false,
        };
        let mut written = Written::default();
        let (commit, other) = (("/wt".to_string(), Step::Commit), ("/other".to_string(), Step::Commit));
        let first = words("", "Port the lane graph");
        written.keep(commit.clone(), first.clone(), &first);
        assert_eq!(written.0.get(&commit), None, "nobody typed it");
        written.keep(commit.clone(), words("", "Lanes: one pass"), &first);
        assert_eq!(written.0.get(&commit), Some(&words("", "Lanes: one pass")));
        assert_eq!(written.0.get(&other), None, "of another folder");
        let pr = ("/wt".to_string(), Step::PullRequest);
        assert_eq!(written.0.get(&pr), None, "of another step");
        written.keep(commit.clone(), words("", " \n"), &first);
        assert_eq!(written.0.get(&commit), None, "an empty message is none");
        let first = words("Port the lane graph", "");
        written.keep(pr.clone(), words("Port the lane graph", "Tested by hand."), &first);
        assert_eq!(
            written.0.get(&pr),
            Some(&words("Port the lane graph", "Tested by hand.")),
            "the title belongs to the text"
        );
    }

    #[test]
    fn a_step_is_there_while_there_is_something_to_do_for_it() {
        let all = state();
        assert_eq!(offered(&all, GitHub::Known(None)), "commit push pr");
        assert_eq!(offered(&all, GitHub::Asked), "commit push", "not twice for one branch");
        assert_eq!(offered(&all, GitHub::Known(Some(pull_request("OPEN")))), "commit push");
        assert_eq!(
            offered(&all, GitHub::Known(Some(pull_request("MERGED")))),
            "commit push pr"
        );
        assert_eq!(offered(&all, GitHub::No("not signed in".into())), "commit push pr?");

        let done = GitState {
            changed: 0,
            unpushed: 0,
            upstream: "origin/argus/fix".into(),
            ..state()
        };
        assert_eq!(offered(&done, GitHub::Known(None)), "pr");
        assert_eq!(offered(&GitState::default(), GitHub::Known(None)), "");
    }

    #[test]
    fn the_default_branch_and_no_branch_have_no_pull_request() {
        let main = GitState {
            branch: "main".into(),
            ..state()
        };
        assert_eq!(offered(&main, GitHub::Known(None)), "commit push");
        let detached = GitState {
            branch: String::new(),
            ..state()
        };
        assert_eq!(offered(&detached, GitHub::Known(None)), "");
        let no_default = GitState {
            default_branch: String::new(),
            ..state()
        };
        assert_eq!(offered(&no_default, GitHub::Known(None)), "commit push");
        let nothing_new = GitState { ahead: 0, ..state() };
        assert_eq!(offered(&nothing_new, GitHub::Known(None)), "commit push");
    }

    #[test]
    fn what_git_says_is_there_while_there_is_work() {
        let why = "this repository has several remotes (fork, origin): push argus/fix once in a terminal";
        let two = GitState {
            remote: String::new(),
            unpushed: 0,
            error: why.into(),
            ..state()
        };
        assert_eq!(
            offered(&two, GitHub::Known(None)),
            "commit",
            "nobody knows where to push"
        );
        assert_eq!(trouble(&two).unwrap(), why.replacen('t', "T", 1));
        let clean = GitState {
            changed: 0,
            ahead: 0,
            ..two
        };
        assert_eq!(trouble(&clean), None, "nothing is to be pushed yet");
        assert_eq!(uncommitted(&clean), Some(0));
        assert_eq!(trouble(&state()), None);
        // Git could not say anything about the folder.
        let nothing = GitState {
            error: "git status failed: fatal: not a git repository".into(),
            ..Default::default()
        };
        assert!(offered(&nothing, GitHub::Known(None)).is_empty() && trouble(&nothing).is_some());
        assert_eq!(uncommitted(&nothing), None);
    }

    #[test]
    fn a_branch_goes_to_the_one_of_its_name() {
        let mut state = state();
        assert_eq!(target(&state).as_deref(), Some("origin/argus/fix"));
        state.remote = "https://example.com/fork.git".into();
        assert_eq!(
            target(&state).as_deref(),
            Some("argus/fix at https://example.com/fork.git")
        );
        state.remote.clear();
        assert_eq!(target(&state), None);
        state = self::state();
        state.branch.clear();
        assert_eq!(target(&state), None);
    }

    #[test]
    fn a_sheet_says_what_git_does_and_what_stays_out() {
        let three = state();
        assert_eq!(
            what(Step::Commit, &three),
            [
                "Git adds all 3 changed files and commits them, as in a terminal: under your name, with your hooks and \
              signing. Nothing is pushed."
            ]
        );
        assert_eq!(
            what(Step::Push, &three),
            [
                "Git pushes 2 commits to origin/argus/fix, a new branch there, as in a terminal. It is never forced: \
                 when the remote has commits that are not here, git refuses.",
                "3 changed files are not committed and stay here."
            ]
        );
        assert_eq!(
            what(Step::PullRequest, &three),
            [
                "GitHub's gh command opens a pull request into main, under your GitHub name.",
                "Before that, git pushes 2 commits to origin/argus/fix, never forced.",
                "3 changed files are not committed and will not be in it."
            ]
        );
        assert_eq!(do_it(Step::Commit, &three), "Commit 3 files");
        assert_eq!(do_it(Step::Push, &three), "Push 2 commits");

        let one = GitState {
            changed: 1,
            unpushed: 1,
            upstream: "origin/argus/fix".into(),
            ..state()
        };
        assert!(what(Step::Commit, &one)[0].starts_with("Git adds the changed file and commits it, "));
        assert!(what(Step::Push, &one)[0].starts_with("Git pushes 1 commit to origin/argus/fix, as in a terminal."));
        assert_eq!(do_it(Step::Commit, &one), "Commit 1 file");
        let there = GitState { unpushed: 0, ..one };
        assert_eq!(
            what(Step::PullRequest, &there)[1..],
            ["1 changed file is not committed and will not be in it."]
        );
        // Its commits are on another branch of the remote already.
        let new = GitState {
            changed: 0,
            upstream: String::new(),
            ..there
        };
        assert_eq!(
            what(Step::PullRequest, &new)[1..],
            ["Before that, git pushes the branch to origin/argus/fix, never forced."]
        );
    }

    #[test]
    fn what_goes_in_is_named_up_to_a_point() {
        let names = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        let many = GitState {
            changed: 60,
            unpushed: 1,
            ahead: 2,
            ..state()
        };
        assert_eq!(goes(Step::Commit, &many, None, &[]), (Vec::new(), 60));
        // 58 of the 60 files are new ones in one folder: nothing is left to name after its line.
        let tree = Worktree {
            dirty: 3,
            changed_files: vec!["a.rs".into(), "b.rs".into(), "new/".into()],
            ..Default::default()
        };
        let (files, count) = goes(Step::Commit, &many, Some(&tree), &[]);
        assert_eq!((files.len(), count), (3, 3));
        // The names that come with the count are the files themselves.
        let named = GitState {
            files: names(50),
            ..many.clone()
        };
        let (files, count) = goes(Step::Commit, &named, Some(&tree), &[]);
        assert_eq!((files, count), (names(NAMED), 60));

        assert_eq!(goes(Step::PullRequest, &many, None, &names(2)), (names(2), 2));
        // One of the two is at the remote. After a merge that need not be the older one.
        assert_eq!(goes(Step::Push, &many, None, &names(2)), (Vec::new(), 1));
        let first = GitState { unpushed: 2, ..many };
        assert_eq!(goes(Step::Push, &first, None, &names(2)), (names(2), 2));
    }

    #[test]
    fn a_sheet_says_who_works_in_the_folder() {
        let session = |client: &str, status: &str| CodexSession {
            client: client.into(),
            status: status.into(),
            worktree: Some("/w".into()),
            ..Default::default()
        };
        let who = |issues: &[Issue], sessions: &[CodexSession], now| at_work(issues, sessions, "p", "/w", now);
        let of_argus = |who| match who {
            AtWork::Argus(line) => line,
            other => panic!("{other:?}"),
        };
        assert_eq!(who(&[], &[session("cli", "done")], 0), AtWork::Nobody);
        assert_eq!(who(&[], &[session("cli", "running")], 0), AtWork::Codex);
        let chat = [session("argus", "waiting"), session("cli", "running")];
        assert!(of_argus(who(&[], &chat, QUIET)).starts_with("A chat is at work"));
        // Its writer lock can be what a Codex that crashed left behind: the daemon goes on then.
        assert_eq!(who(&[], &chat[..1], QUIET + 1), AtWork::Codex);
        assert!(matches!(
            who(&[], &[session("argus", "running")], QUIET + 1),
            AtWork::Argus(_)
        ));

        let mut issue = Issue {
            project_id: "p".into(),
            worktree: Some("/w".into()),
            ..Default::default()
        };
        issue.run.state = "running".into();
        issue.run.mode = Some("plan".into());
        let runs = std::slice::from_ref(&issue);
        assert_eq!(who(runs, &[], 0), AtWork::Nobody, "it only reads");
        issue.run.mode = Some("work".into());
        assert!(of_argus(who(&[issue], &[], 0)).starts_with("The Board has a run"));
    }

    /// A daemon that answers one request after the other, and what each of them was.
    fn daemon(answers: Vec<(&'static str, &'static str)>) -> (Client, mpsc::Receiver<(String, String)>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Client::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let (heard, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for (status, answer) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut length) = (String::new(), 0);
                request.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    request.read_line(&mut line).unwrap();
                    let line = line.trim().to_lowercase();
                    match line.strip_prefix("content-length:") {
                        Some(n) => length = n.trim().parse().unwrap(),
                        None if line.is_empty() => break,
                        None => {}
                    }
                }
                let mut body = vec![0; length];
                request.read_exact(&mut body).unwrap();
                let first = first.trim().trim_end_matches(" HTTP/1.1").to_string();
                heard.send((first, String::from_utf8(body).unwrap())).unwrap();
                let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\n", answer.len());
                write!(stream, "{head}connection: close\r\n\r\n{answer}").unwrap();
            }
        });
        (client, asked)
    }

    #[test]
    fn a_step_is_done_only_on_the_branch_that_the_sheet_named() {
        const HEALTH: (&str, &str) = ("200 OK", r#"{"ok":true,"api":"/argus/api"}"#);
        const ON_FIX: (&str, &str) = ("200 OK", r#"{"branch":"argus/fix","changed":3}"#);
        let commit = GitAction {
            worktree: "/w".into(),
            action: "commit",
            message: "Retry later".into(),
            ..Default::default()
        };
        let asked = |heard: &mpsc::Receiver<(String, String)>| -> Vec<String> {
            heard.try_iter().map(|(line, _)| line).collect()
        };
        let look = "GET /argus/api/projects/p/git?worktree=%2Fw";

        let said = (
            "200 OK",
            r#"{"ok":true,"text":"Committed 3 files as 1a2b3c4 on argus/fix."}"#,
        );
        let (client, heard) = daemon(vec![HEALTH, ON_FIX, said]);
        let done = act(&client, "p", "argus/fix", &commit).unwrap();
        assert_eq!(done.text, "Committed 3 files as 1a2b3c4 on argus/fix.");
        let requests: Vec<(String, String)> = heard.try_iter().collect();
        assert_eq!((requests.len(), requests[1].0.as_str()), (3, look));
        assert_eq!(requests[2].0, "POST /argus/api/projects/p/git");
        let body: Value = serde_json::from_str(&requests[2].1).unwrap();
        assert_eq!(
            (&body["do"], &body["message"]),
            (&"commit".into(), &"Retry later".into())
        );

        let (client, heard) = daemon(vec![HEALTH, ("200 OK", r#"{"branch":"main","changed":3}"#), said]);
        assert_eq!(
            act(&client, "p", "argus/fix", &commit).unwrap_err(),
            "The folder is on main now, not on argus/fix. Nothing was done."
        );
        assert_eq!(asked(&heard), ["GET /health", look], "nothing was posted");

        let refused = (
            "400 Bad Request",
            r#"{"error":"nothing was committed: lint failed\n3 errors"}"#,
        );
        let (client, _heard) = daemon(vec![HEALTH, ON_FIX, refused]);
        assert_eq!(
            act(&client, "p", "argus/fix", &commit).unwrap_err(),
            "nothing was committed: lint failed\n3 errors"
        );
    }

    #[test]
    fn the_first_words_come_from_the_issue_or_the_newest_chat() {
        let session = |title: &str, folder: &str, updated_at| CodexSession {
            title: title.into(),
            worktree: Some(folder.into()),
            updated_at,
            ..Default::default()
        };
        let issue = |project: &str, folder: &str, title: &str| Issue {
            project_id: project.into(),
            worktree: Some(folder.into()),
            title: title.into(),
            ..Default::default()
        };
        let mut sessions = vec![
            session("An old one", "/w", 10),
            session("Fix  the\n[$retry](x)", "/w", 20),
            session("Elsewhere", "/v", 30),
        ];
        sessions.push(CodexSession {
            background: true,
            ..session("Make a title", "/w", 40)
        });
        let issues = [issue("p", "/w", "Retry webhooks"), issue("q", "/w", "Not mine")];
        let title = |issues: &[Issue], folder, since| title_of_work(issues, &sessions, "p", folder, since);
        assert_eq!(title(&issues, "/w", 0), "Retry webhooks");
        assert_eq!(title(&[], "/w", 0), "Fix the $retry");
        assert_eq!(title(&[], "/w", 21), "", "it ended before the last commit");
        assert_eq!(title(&issues[1..], "/x", 0), "");
        // A session without a worktree is at home where it ran.
        let plain = CodexSession {
            cwd: "/x".into(),
            title: "Plain".into(),
            ..Default::default()
        };
        assert_eq!(title_of_work(&[], &[plain], "p", "/x", 0), "Plain");
    }
}

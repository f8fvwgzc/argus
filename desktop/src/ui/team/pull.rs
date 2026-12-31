//! The dialog that opens pull requests from a branch of a workspace: one for each repository.
//!
//! ```text
//!  Pull request from #fix-login
//!  Title  [Fix login                                   ]
//!  Text   [                                            ]
//!  [x] web          4 commits to main
//!  [ ] deployment   not on this computer
//!  Not in it: Tomo's changes in web, they do not fit yet.
//!  Argus pushes the branch with your GitHub account. Nobody but a person merges it.
//!  [x] Draft                       [Cancel] [Open 2 pull requests]
//! ```
//!
//! - The engine says for each repository whether it can open one (`pull_ready`): what is missing
//!   stands here before anything is typed.
//! - It answers at once and works on. The dialog then has a line for each repository, and the one
//!   that failed can be tried again alone. The page of the branch shows the same.
//! - What is typed stays with the app until the pull requests are open, also when the dialog is
//!   closed before.
//! - The addresses come from another computer, or from GitHub: only `https://` is opened.

use std::collections::{BTreeSet, HashMap};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::branches::one::web_address;
use super::data::TeamData;
use super::dialogs::{field, notice, plain_refusal, quiet, refused};
use super::words::files;
use super::{calls, core_words};
use crate::api::team::Workspace;
use crate::api::workspace::{Branch, BranchRepo, Pull, copy, pull};
use crate::theme::{self, Palette};
use crate::ui::composer;
use crate::ui::overlay::{self, ButtonHeights as _, Width};
use crate::ui::widgets::{Tone, counted};

/// Whose account it is, and who has the last word.
pub const MEANS: &str = "Argus pushes the branch with your GitHub account. Nobody but a person merges it.";
/// What stands in the place of the button's number while nothing is ticked.
pub const NO_REPOSITORY: &str = "Tick at least one repository.";
pub const NOTHING_YET: &str =
    "There is nothing to open yet: this branch has no commits in a repository of this computer.";
/// All repositories of the branch are on the computer of another member.
pub const NONE_HERE: &str = "The repositories of this branch are not on this computer. A person on a computer \
                             that has them opens the pull request.";
const WENT_WRONG: &str = "it did not work";

/// Why no repository can be ticked while nothing is missing: the pull requests are there already,
/// there is nothing to put into one, or the repositories are on another computer.
pub fn nothing_to_open(workspace: &Workspace, branch: &Branch) -> &'static str {
    let is_there = |repo: &BranchRepo| {
        workspace
            .repo(&repo.repo)
            .is_some_and(|known| known.elsewhere.is_some())
    };
    if !branch.repos.is_empty() && branch.repos.iter().all(|repo| !repo.connected && is_there(repo)) {
        return NONE_HERE;
    }
    let is_open = |repo: &&BranchRepo| repo.pull.as_ref().is_some_and(|pull| pull.state == pull::OPEN);
    match branch.repos.iter().filter(is_open).count() {
        0 => NOTHING_YET,
        1 => {
            "The pull request of this branch is open already. The page of the branch shows it, and what is not in it yet."
        }
        _ => {
            "The pull requests of this branch are open already. The page of the branch shows them, and what is not in \
             them yet."
        }
    }
}

/// The name of a branch in words: the title a pull request begins with.
pub fn title_of(branch: &str) -> String {
    let words = branch
        .split(['-', '_'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// A repository in the list of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// A pull request can be opened there.
    pub can: bool,
    /// It is ticked at first.
    pub first: bool,
    /// What would go in, or why nothing can.
    pub note: String,
    /// The engine says what is missing: the person can do something about it.
    pub missing: bool,
}

pub fn rows(workspace: &Workspace, branch: &Branch) -> Vec<Row> {
    let is_there = |repo: &BranchRepo| {
        workspace
            .repo(&repo.repo)
            .is_some_and(|known| known.elsewhere.is_some())
    };
    let row = |repo: &BranchRepo| {
        let ready = repo.pull_ready.as_ref();
        let commits = counted(repo.ahead, "commit");
        let goes = match ready
            .and_then(|ready| ready.base.as_deref())
            .filter(|base| !base.is_empty())
        {
            Some(base) => format!("{commits} to {base}"),
            None => commits,
        };
        let why = ready.filter(|ready| !ready.ok);
        let why = why.map(|ready| ready.why.clone().unwrap_or_else(|| "not possible now".into()));
        let before = repo.pull.as_ref();
        let (can, note) = match (before.filter(|pull| pull.state == pull::OPEN), &why) {
            (Some(pull), _) => (false, format!("#{} is open already", pull.number)),
            // Who has it opens it: with the account of that person, or by the agent there.
            (None, _) if !repo.connected && is_there(repo) => (false, core_words::PULLS_THERE.into()),
            (None, _) if !repo.connected => (false, "not on this computer".into()),
            (None, _) if repo.ahead <= 0 => (false, "no commits yet".into()),
            (None, Some(why)) => (false, plain_refusal(why, &[])),
            (None, None) => match before {
                // One that is over: another one is possible, and nobody means it by itself.
                Some(pull) => (true, format!("{goes} · #{} is {}", pull.number, over(pull))),
                None => (true, goes),
            },
        };
        let missing = !can && repo.connected && repo.ahead > 0 && why.is_some() && before.is_none();
        Row {
            id: repo.repo.clone(),
            name: workspace.repo_name(&repo.repo).into(),
            can,
            first: can && before.is_none(),
            note,
            missing,
        }
    };
    branch.repos.iter().map(row).collect()
}

fn over(pull: &Pull) -> &'static str {
    match pull.state.as_str() {
        pull::MERGED => "merged",
        _ => "closed",
    }
}

/// What the engine misses, when that is why nothing can be opened: it stands in the place of the
/// fields.
pub fn cannot(rows: &[Row]) -> Option<&str> {
    let none = !rows.iter().any(|row| row.can);
    none.then(|| rows.iter().find(|row| row.missing))
        .flatten()
        .map(|row| row.note.as_str())
}

/// What will not be in the pull requests of these repositories, though somebody changed it for
/// this branch: changes that do not fit, and the own ones that were not sent.
pub fn left_out(workspace: &Workspace, branch: &Branch, repos: &BTreeSet<String>) -> Vec<String> {
    let mut lines = Vec::new();
    for repo in branch.repos.iter().filter(|repo| repos.contains(&repo.repo)) {
        let name = workspace.repo_name(&repo.repo);
        let of = |id: &str| match workspace.member(id) {
            _ if id == workspace.me => "your".to_string(),
            Some(member) => format!("{}'s", member.name),
            None => "somebody's".to_string(),
        };
        let mut whose: Vec<String> = repo.conflicts.iter().map(|conflict| of(&conflict.member)).collect();
        whose.extend(repo.stuck.iter().map(|stuck| of(&stuck.member)));
        whose.dedup();
        for whose in whose {
            lines.push(format!("Not in it: {whose} changes in {name}, they do not fit yet."));
        }
        let mine = repo
            .copy
            .as_ref()
            .filter(|copy| copy.state == copy::CHANGED && copy.files > 0);
        lines.extend(mine.map(|copy| {
            format!(
                "Not in it: {} you changed in {name} and did not send.",
                files(copy.files)
            )
        }));
    }
    lines
}

/// How far a pull request is that was asked for here.
#[derive(Debug, Clone, PartialEq)]
pub enum Got {
    Opening,
    Opened(Pull),
    Failed(String),
}

pub fn got(repo: &BranchRepo) -> Got {
    match (&repo.publishing, &repo.pull) {
        (Some(publishing), _) if publishing.state == "working" => Got::Opening,
        (Some(publishing), _) => Got::Failed(plain_refusal(publishing.why.as_deref().unwrap_or(WENT_WRONG), &[])),
        (None, Some(pull)) if pull.state == pull::OPEN => Got::Opened(pull.clone()),
        // The engine did not begin yet.
        (None, _) => Got::Opening,
    }
}

/// What was typed for the pull requests of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Words {
    title: String,
    text: String,
    draft: bool,
}

/// What was typed and not sent, by the ids of the branches.
#[derive(Default)]
struct Written(HashMap<String, Words>);

impl Global for Written {}

struct PullForm {
    data: Entity<TeamData>,
    workspace: String,
    branch: String,
    title: Entity<InputState>,
    text: Entity<TextareaState>,
    draft: bool,
    ticks: BTreeSet<String>,
    /// The repositories one was asked for: from then on the dialog tells how far they are.
    asked: Vec<String>,
    /// The engine did not answer yet.
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Asks for the title, the text and the repositories.
pub fn open(data: &Entity<TeamData>, workspace: &str, branch: &str, window: &mut Window, cx: &mut App) {
    let Some(held) = data.read(cx).workspace(workspace).cloned() else {
        return;
    };
    let Some(of) = held.branch(branch).cloned() else { return };
    let first = rows(&held, &of).into_iter().filter(|row| row.first);
    let ticks: BTreeSet<String> = first.map(|row| row.id).collect();
    let written = cx.default_global::<Written>().0.get(&of.id).cloned();
    let words = written.unwrap_or_else(|| Words {
        title: title_of(&of.name),
        text: String::new(),
        draft: true,
    });
    let data = data.clone();
    let form = cx.new(|cx| {
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Title")
                .default_value(words.title)
        });
        let text = cx.new(|cx| {
            let input = TextareaState::new(window, cx).auto_grow(3, 8);
            input.placeholder("What it does and how it was tested. It can stay empty.")
        });
        composer::put(&text, words.text, window, cx);
        cx.observe(&title, |_: &mut PullForm, _, cx| cx.notify()).detach();
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        cx.observe_self(PullForm::keep).detach();
        PullForm {
            data,
            workspace: held.id.clone(),
            branch: of.id.clone(),
            title,
            text,
            draft: words.draft,
            ticks,
            asked: Vec::new(),
            sent: false,
            refusal: None,
            dialog: None,
        }
    });
    let dialog = overlay::open(
        format!("Pull request from #{}", of.name),
        Width::Large,
        &form,
        window,
        cx,
    );
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

impl PullForm {
    fn words(&self, cx: &App) -> Words {
        Words {
            title: self.title.read(cx).value().trim().to_string(),
            text: self.text.read(cx).value().trim().to_string(),
            draft: self.draft,
        }
    }

    /// Leaves what is typed with the app, until the engine took it.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if self.asked.is_empty() {
            let words = self.words(cx);
            cx.default_global::<Written>().0.insert(self.branch.clone(), words);
        }
    }

    fn look(&self, cx: &App) -> Option<(Workspace, Branch)> {
        let workspace = self.data.read(cx).workspace(&self.workspace)?.as_ref().clone();
        let branch = workspace.branch(&self.branch)?.clone();
        Some((workspace, branch))
    }

    /// Opens a pull request in each of these repositories.
    fn send(&mut self, repos: Vec<String>, cx: &mut Context<Self>) {
        let words = self.words(cx);
        if self.sent || repos.is_empty() || words.title.is_empty() {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id, branch) = (self.data.clone(), self.workspace.clone(), self.branch.clone());
        let asked = repos.clone();
        let task = state.read(cx).call(cx, move |client| {
            calls::open_pulls(client, &id, &branch, &repos, &words.title, &words.text, words.draft)
        });
        cx.spawn(async move |this, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            let refused = answer.as_ref().err().cloned();
            data.update(cx, |data, cx| match answer {
                Ok(workspace) => data.took_workspace(workspace, cx),
                Err(_) => data.refresh(cx),
            });
            let shown = this.update(cx, |this, cx| {
                this.sent = false;
                match refused.clone() {
                    None => {
                        let new: Vec<String> = asked.into_iter().filter(|repo| !this.asked.contains(repo)).collect();
                        this.asked.extend(new);
                        cx.default_global::<Written>().0.remove(&this.branch);
                    }
                    Some(why) => {
                        let names = [
                            ("title", "The title"),
                            ("body", "The text"),
                            ("repos", "The repositories"),
                        ];
                        this.refusal = Some(plain_refusal(&why, &names).into());
                    }
                }
                cx.notify();
            });
            if let (Some(why), Err(_)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }

    /// The rows with their ticks.
    fn repositories(&self, rows: &[Row], p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = |row: &Row| {
            let id = row.id.clone();
            let tick = Checkbox::new(SharedString::from(format!("branch-pull-repo-{id}")))
                .label(row.name.clone())
                .checked(row.can && self.ticks.contains(&id))
                .disabled(!row.can || self.sent)
                .on_click(cx.listener(move |this, tick: &bool, _, cx| {
                    match tick {
                        true => this.ticks.insert(id.clone()),
                        false => this.ticks.remove(&id),
                    };
                    cx.notify();
                }));
            h_flex()
                .w_full()
                .gap(theme::MD)
                .child(div().w(px(200.)).flex_none().overflow_hidden().child(tick))
                .child(div().flex_1().min_w_0().child(quiet(row.note.clone(), p)))
        };
        v_flex()
            .w_full()
            .gap(theme::SM)
            .children(rows.iter().map(row).collect::<Vec<_>>())
            .into_any_element()
    }

    /// How far each pull request is that was asked for.
    fn progress(&self, workspace: &Workspace, branch: &Branch, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut lines: Vec<AnyElement> = Vec::new();
        for repo in branch.repos.iter().filter(|repo| self.asked.contains(&repo.repo)) {
            let name = workspace.repo_name(&repo.repo);
            let line = h_flex()
                .w_full()
                .min_h(theme::BUTTON_SMALL)
                .gap(theme::SM)
                .text_size(theme::CAPTION);
            let line = match got(repo) {
                Got::Opening => line.text_color(p.dim).child(format!("{name}: opening a pull request…")),
                Got::Opened(pull) => {
                    let link = web_address(pull.url.as_deref()).map(|url| {
                        Button::new(SharedString::from(format!("branch-pull-show-{}", repo.repo)))
                            .label("Show it on GitHub")
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    });
                    line.text_color(p.ink)
                        .child(div().min_w_0().child(format!("{name} #{} opened", pull.number)))
                        .children(link)
                }
                Got::Failed(why) => {
                    let id = repo.repo.clone();
                    let again = Button::new(SharedString::from(format!("branch-pull-again-{id}")))
                        .label("Try again")
                        .dense()
                        .rounded(theme::RADIUS_BUTTON)
                        .disabled(self.sent)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(vec![id.clone()], cx)));
                    line.child(div().flex_1().min_w_0().child(refused(format!("{name}: {why}"), p)))
                        .child(div().flex_none().child(again))
                }
            };
            lines.push(line.into_any_element());
        }
        v_flex().w_full().gap(theme::SM).children(lines).into_any_element()
    }

    /// The dialog while nothing can be opened: why, and to look again.
    fn missing(&self, why: &str, window: &Window, p: &Palette) -> AnyElement {
        let data = self.data.clone();
        let foot = overlay::foot()
            .child(overlay::cancel("branch-pull-cancel", false).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("branch-pull-look", "Try again")
                    .primary()
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.refresh(cx))),
            );
        overlay::inside(notice(why.to_string(), p), foot, window).into_any_element()
    }
}

impl Render for PullForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let close = |label: &'static str| {
            let button = overlay::button("branch-pull-close", label);
            overlay::foot().child(button.on_click(|_, window, cx| window.close_dialog(cx)))
        };
        let Some((workspace, branch)) = self.look(cx) else {
            return overlay::inside(quiet("This branch is gone.", &p), close("Close"), window).into_any_element();
        };
        if !self.asked.is_empty() {
            let body = v_flex()
                .gap(theme::MD)
                .child(self.progress(&workspace, &branch, &p, cx))
                .children(self.refusal.clone().map(|why| refused(why, &p)))
                .child(quiet(
                    "You can close this window: the page of the branch shows the same.",
                    &p,
                ));
            return overlay::inside(body, close("Close"), window).into_any_element();
        }
        let rows = rows(&workspace, &branch);
        if let Some(why) = cannot(&rows) {
            return self.missing(why, window, &p);
        }
        if !rows.iter().any(|row| row.can) {
            let body = v_flex()
                .gap(theme::MD)
                .child(quiet(nothing_to_open(&workspace, &branch), &p))
                .child(self.repositories(&rows, &p, cx));
            return overlay::inside(body, close("Close"), window).into_any_element();
        }
        let chosen: BTreeSet<String> = rows
            .iter()
            .filter(|row| row.can && self.ticks.contains(&row.id))
            .map(|row| row.id.clone())
            .collect();
        let not_in_it = left_out(&workspace, &branch, &chosen);
        let can = !chosen.is_empty() && !self.words(cx).title.is_empty() && !self.sent;
        let label = match chosen.len() {
            0 | 1 => "Open pull request".to_string(),
            n => format!("Open {n} pull requests"),
        };
        let small = |text: String| div().w_full().text_size(theme::CAPTION).text_color(p.warn).child(text);
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Title", Input::new(&self.title).disabled(self.sent), None, &p))
            .child(field("Text", Textarea::new(&self.text).disabled(self.sent), None, &p))
            .child(field("Repositories", self.repositories(&rows, &p, cx), None, &p))
            .when(chosen.is_empty(), |body| body.child(quiet(NO_REPOSITORY, &p)))
            .children((!not_in_it.is_empty()).then(|| {
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .children(not_in_it.into_iter().map(small))
            }))
            .child(quiet(MEANS, &p))
            .children(self.refusal.clone().map(|why| refused(why, &p)));
        let repos: Vec<String> = chosen.into_iter().collect();
        let foot = overlay::foot()
            .child(
                Checkbox::new("branch-pull-draft")
                    .label("Draft")
                    .checked(self.draft)
                    .disabled(self.sent)
                    .on_click(cx.listener(|this, draft: &bool, _, cx| {
                        this.draft = *draft;
                        cx.notify();
                    })),
            )
            .child(overlay::gap())
            .child(overlay::cancel("branch-pull-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("branch-pull-open", label)
                    .primary()
                    .loading(self.sent)
                    .disabled(!can)
                    .on_click(cx.listener(move |this, _, _, cx| this.send(repos.clone(), cx))),
            );
        overlay::inside(body, foot, window).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A branch in web, api and deployment, with `web` laid over the first.
    fn shop(web: Value) -> (Workspace, Branch) {
        let mut first = json!({
            "repo": "r_web", "connected": true, "files": 5, "ahead": 4,
            "pull_ready": {"ok": true, "base": "main"},
        });
        for (key, value) in web.as_object().unwrap() {
            first[key] = value.clone();
        }
        let workspace: Workspace = serde_json::from_value(json!({
            "id": "w_1", "name": "shop", "role": "admin", "me": "fp_bat", "open": true,
            "members": [
                {"id": "fp_bat", "name": "Bat", "me": true, "state": "online"},
                {"id": "fp_tomo", "name": "Tomo", "state": "away"},
            ],
            "repos": [
                {"id": "r_web", "name": "web", "project_id": "p1"},
                {"id": "r_api", "name": "api", "project_id": "p2"},
                {"id": "r_deployment", "name": "deployment"},
            ],
            "branches": [{"id": "b_1", "name": "fix-login", "state": "open", "repos": [
                first,
                {"repo": "r_api", "connected": true, "ahead": 1, "pull_ready": {"ok": true, "base": "main"}},
                {"repo": "r_deployment", "connected": false, "ahead": 2},
            ]}],
        }))
        .unwrap();
        let branch = workspace.branches[0].clone();
        (workspace, branch)
    }

    #[test]
    fn a_title_begins_with_the_name_of_the_branch_in_words() {
        assert_eq!(title_of("fix-login"), "Fix login");
        assert_eq!(title_of("v2.1_prices-"), "V2.1 prices");
        assert_eq!(title_of(""), "");
    }

    #[test]
    fn each_repository_says_what_goes_in_or_why_nothing_can() {
        let (workspace, branch) = shop(json!({}));
        let rows = rows(&workspace, &branch);
        let notes: Vec<&str> = rows.iter().map(|row| row.note.as_str()).collect();
        assert_eq!(notes, ["4 commits to main", "1 commit to main", "not on this computer"]);
        assert_eq!(
            rows.iter().map(|row| row.first).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert!(!rows[2].can, "nobody opens one for a repository that is not here");
        let note = |web: Value| {
            let (workspace, branch) = shop(web);
            let row = super::rows(&workspace, &branch).remove(0);
            (row.can, row.first, row.note)
        };
        assert_eq!(note(json!({"ahead": 0})), (false, false, "no commits yet".into()));
        let open = json!({"pull": {"number": 12, "state": "open"}});
        assert_eq!(note(open), (false, false, "#12 is open already".into()));
        // A second one is possible after the first is over, and nobody means it by itself.
        let over = json!({"pull": {"number": 12, "state": "merged"}});
        assert_eq!(note(over), (true, false, "4 commits to main · #12 is merged".into()));
    }

    #[test]
    fn a_branch_whose_pull_requests_are_open_is_not_called_empty() {
        let open = json!({"pull": {"number": 12, "state": "open"}});
        let (workspace, mut branch) = shop(open.clone());
        assert!(nothing_to_open(&workspace, &branch).starts_with("The pull request of this branch is open already."));
        branch.repos[1].pull = branch.repos[0].pull.clone();
        assert!(nothing_to_open(&workspace, &branch).starts_with("The pull requests of this branch are open already."));
        // One that is over is none that is open.
        let over = json!({"ahead": 0, "pull": {"number": 12, "state": "merged"}});
        let (workspace, branch) = shop(over);
        assert_eq!(nothing_to_open(&workspace, &branch), NOTHING_YET);
    }

    #[test]
    fn what_is_missing_is_said_before_anything_is_typed() {
        let why = "GitHub's program gh is not signed in: run `gh auth login`.";
        let out = json!({"pull_ready": {"ok": false, "why": why}});
        let (workspace, mut branch) = shop(out.clone());
        // One can be opened: the fields are there, and the row says why the other cannot.
        assert_eq!(cannot(&rows(&workspace, &branch)), None);
        branch.repos[1].pull_ready = branch.repos[0].pull_ready.clone();
        let rows = rows(&workspace, &branch);
        assert_eq!(
            cannot(&rows),
            Some("GitHub's program gh is not signed in: run gh auth login.")
        );
        // No commits, and nothing missing: that is another sentence.
        let (workspace, mut branch) = shop(json!({"ahead": 0}));
        branch.repos[1].ahead = 0;
        assert_eq!(cannot(&super::rows(&workspace, &branch)), None);
    }

    #[test]
    fn what_will_not_be_in_it_is_named() {
        let (workspace, branch) = shop(json!({
            "conflicts": [{"member": "fp_tomo", "agent": false, "mine": false, "files": ["a", "b"]}],
            "copy": {"worktree": "/c", "state": "changed", "files": 2},
        }));
        let chosen = |repos: &[&str]| repos.iter().map(ToString::to_string).collect();
        assert_eq!(
            left_out(&workspace, &branch, &chosen(&["r_web", "r_api"])),
            [
                "Not in it: Tomo's changes in web, they do not fit yet.",
                "Not in it: 2 files you changed in web and did not send."
            ]
        );
        assert!(left_out(&workspace, &branch, &chosen(&["r_api"])).is_empty());
    }

    #[test]
    fn each_pull_request_says_how_far_it_is() {
        let got_of = |web: Value| {
            let (_, branch) = shop(web);
            got(&branch.repos[0])
        };
        assert_eq!(got_of(json!({})), Got::Opening, "the engine did not begin yet");
        assert_eq!(got_of(json!({"publishing": {"state": "working"}})), Got::Opening);
        let failed = json!({"publishing": {"state": "failed", "why": "The remote has other commits."}});
        assert_eq!(got_of(failed), Got::Failed("The remote has other commits.".into()));
        let opened = json!({"pull": {"number": 12, "state": "open", "url": "https://example.test/12"}});
        assert!(matches!(got_of(opened), Got::Opened(pull) if pull.number == 12));
    }
}

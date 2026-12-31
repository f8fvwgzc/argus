//! The page of one branch: who works on it, what they change right now, and the own copy.
//!
//! ```text
//!  ‹ #fix-login   web · api · made by Saraa          [Ask an agent] [Pull request…] […]
//!    web #12 draft ↗ · api: none yet
//!  ! Your changes and newer ones in the branch touch the same lines in web: …  [Fix by hand]
//!  [Together] [You] [● Saraa's agent] [Tomo]                                       3 s ago
//!  ┌ web · 2 files ───────────┬ web  src/login.tsx                       +12 −3 ┐
//!  │ src/login.tsx    +12 −3  │ 41 41   function Login() {                      │
//!  ├──────────────────────────┴─────────────────────────────────────────────────┤
//!  │ You changed 2 files in web. They are not sent. [Show in Finder] [Send my changes] │
//! ```
//!
//! - One chooses a person, never a repository: the files of all of them are in one list
//!   ([`ChangesView`]). The person is a part of the place, so Back goes to the one before.
//! - What is said and what can be done is worked out in `words.rs`, what a click does in
//!   `steps.rs`. One step at a time: while it is on its way its place says so.
//! - What came of a step stays on the page until the next one: which files were not sent is
//!   nowhere else.
//! - A viewer sees names and numbers. A member that was removed still finds the own folders.

use std::path::Path;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::steps::{self, Outcome, Repo, Step};
use super::words::{self, Act, Line, Person};
use crate::api::team::{Workspace, presence};
use crate::api::workspace::{Branch, BranchRepo, Of, Pull, Where, Whose, pull};
use crate::state::{AppState, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::overlay::{ButtonHeights as _, Question};
use crate::ui::projects::style;
use crate::ui::team::changes::{ChangesView, Said, Target};
use crate::ui::team::core_cards::works_line;
use crate::ui::team::data::TeamData;
use crate::ui::team::dialogs::{Ask, plain_refusal};
use crate::ui::team::page;
use crate::ui::team::words::files;
use crate::ui::widgets::{self, DotState, Tone, unix_now, wide_tip};
use crate::ui::{icons, parts};

/// Under this width of the page a button of the head is only its icon.
const NARROW: f32 = 640.;

/// Asked before a copy is made: others see what is changed in it.
pub const COPY_TEXT: &str = "Teammates see what you change in it, also before you send it.";
/// What closing a branch means.
pub const CLOSE_TEXT: &str = "Nobody can send changes to it any more. The copies stay on each computer.";
/// What removing the own copy means.
pub const REMOVE_TEXT: &str = "Its folder goes from this computer, and with it the files that git ignores. What you \
                               sent stays in the branch. While something else in it was not sent, it stays.";
/// What removing the folder of a member's agent means.
pub const REMOVE_GUEST_TEXT: &str = "The folder is removed from this computer. What the agent sent stays in the \
                                     branch. A folder with changes that are not sent is not removed. The agent gets a \
                                     new folder when it works here again.";
/// What giving up a fix means.
/// Not only the files with marks: a picture, or a file that one side deleted, goes back too.
pub const STOP_TEXT: &str = "All files of this conflict go back to how they were before you began, those without marks too. What you changed in them since then is gone. Everything else in your copy stays.";

/// Where on the page something was clicked, and where it is told what came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    Top,
    Foot,
}

/// A step that is on its way.
struct Busy {
    of: (String, String),
    spot: Spot,
    said: String,
}

/// Files without marks of a repository, each with its tick: the person looked at it.
#[derive(Debug, PartialEq)]
struct Looks {
    repo: String,
    files: Vec<(String, bool)>,
}

impl Looks {
    /// The files that are still to be looked at in `repo`; none when there are none. A tick stays:
    /// nobody has to look at a file again because another one was not right yet.
    fn after(before: Option<Self>, repo: String, files: Vec<String>) -> Option<Self> {
        let ticked = |file: &String| {
            let before = before.as_ref().filter(|before| before.repo == repo);
            before.is_some_and(|before| before.files.contains(&(file.clone(), true)))
        };
        let files: Vec<(String, bool)> = files
            .into_iter()
            .map(|file| {
                let tick = ticked(&file);
                (file, tick)
            })
            .collect();
        match files.is_empty() {
            // The one of another repository goes on.
            true => before.filter(|before| before.repo != repo),
            false => Some(Self { repo, files }),
        }
    }
}

pub struct BranchView {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    changes: Entity<ChangesView>,
    /// The ids of the workspace and of the branch that are shown.
    shown: Option<(String, String)>,
    busy: Option<Busy>,
    news: Option<(Spot, Outcome)>,
    looks: Option<Looks>,
    _subscriptions: Vec<Subscription>,
}

impl BranchView {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, cx: &mut Context<Self>) -> Self {
        let changes = cx.new(|cx| ChangesView::new(state.clone(), cx));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.observe(&data, |this, _, cx| this.follow(cx)),
            cx.observe(&changes, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            state,
            data,
            changes,
            shown: None,
            busy: None,
            news: None,
            looks: None,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Whose changes the place names.
    fn of(&self, cx: &App) -> Of {
        Of::from_key(&self.state.read(cx).place.workspace_of)
    }

    /// Goes along with the place and with what the engine answers.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.state.read(cx).place.open_branch().map(String::from) else {
            return;
        };
        let data = self.data.read(cx);
        let (listening, workspace) = (data.listening(), data.shown_workspace(cx));
        let Some(workspace) = workspace else { return };
        let shown = (workspace.id.clone(), id.clone());
        if self.shown.as_ref() != Some(&shown) {
            (self.shown, self.news, self.looks) = (Some(shown), None, None);
        }
        if let Some(branch) = workspace.branch(&id).filter(|_| workspace.takes_part()) {
            let of = self.of(cx);
            let named = |repo: &BranchRepo| (repo.repo.clone(), workspace.repo_name(&repo.repo).to_string());
            let repos: Vec<(String, String)> = words::asked(&workspace, branch, &of).into_iter().map(named).collect();
            let said = Said {
                nothing: words::nothing(&workspace, branch, &of, listening),
                asking: words::asking(&workspace, &of),
                away: words::unread(&workspace, branch, &of),
            };
            let target = Target {
                workspace: workspace.id.clone(),
                at: Where::Branch(id),
                of,
            };
            self.changes
                .update(cx, |changes, cx| changes.show(target, &repos, said, cx));
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- steps

    fn step(&mut self, spot: Spot, step: Step, count: i64, cx: &mut Context<Self>) {
        let Some(of) = self.shown.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        self.news = None;
        self.busy = Some(Busy {
            of: of.clone(),
            spot,
            said: step.working(count),
        });
        cx.notify();
        let (workspace, branch) = of.clone();
        let fixes = step.fixes().map(String::from);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| Ok(steps::run(client, &workspace, &branch, &step)));
        cx.spawn(async move |weak, cx| {
            let outcome = task.await.unwrap_or_default();
            weak.update(cx, |this, cx| {
                this.busy = None;
                this.took(of, spot, fixes, outcome, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what came of a step. One that ends when another page is open is told on the card
    /// under the page: a refusal is never lost. `fixes`: the repository of a step that fixes lines.
    fn took(
        &mut self,
        of: (String, String),
        spot: Spot,
        fixes: Option<String>,
        mut outcome: Outcome,
        cx: &mut Context<Self>,
    ) {
        let workspace = outcome.workspace.take();
        self.data.update(cx, |data, cx| match workspace {
            Some(workspace) => data.took_workspace(workspace, cx),
            None => data.refresh(cx),
        });
        let open = self.state.read(cx).place.open_branch() == Some(of.1.as_str());
        if !open || self.shown.as_ref() != Some(&of) {
            let not: Vec<String> = [outcome.left, outcome.refused].concat();
            let (text, tone) = match not.is_empty() {
                true => (outcome.done.join(" "), Tone::Ok),
                false => ([outcome.done, not].concat().join(" "), Tone::Bad),
            };
            if !text.is_empty() {
                self.state.update(cx, |state, cx| state.say(text, tone, cx));
            }
            return;
        }
        if let Some((settled, repo)) = outcome.settled.take().zip(fixes) {
            self.looks = Looks::after(self.looks.take(), repo, settled.choose);
        }
        self.news = Some((spot, outcome));
        // What is shown was read before it.
        self.changes.update(cx, |changes, cx| changes.again(cx));
        cx.notify();
    }

    /// Does what a button offers; what cannot be taken back is asked for first.
    fn act(
        &mut self,
        spot: Spot,
        act: &Act,
        workspace: &Workspace,
        branch: &Branch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = |id: &String| Repo {
            id: id.clone(),
            name: workspace.repo_name(id).into(),
        };
        let repos = |ids: &[String]| ids.iter().map(repo).collect::<Vec<Repo>>();
        match act {
            Act::Show(folders) => folders.iter().for_each(|folder| cx.reveal_path(Path::new(folder))),
            Act::Copy(ids) => {
                let question = Question::new(format!("Work on #{} here?", branch.name))
                    .text(format!("Argus makes a folder for #{}. {COPY_TEXT}", branch.name))
                    .ok("Work on it here");
                self.ask(question, spot, Step::Copy(repos(ids)), window, cx);
            }
            Act::Send { repos: ids, whose } => {
                let asked = |repo: &&BranchRepo| ids.contains(&repo.repo);
                let count = |repo: &BranchRepo| match whose {
                    Whose::Mine => repo.copy.as_ref().map(|copy| copy.files),
                    Whose::MyAgent => repo.agent_copy.as_ref().map(|copy| copy.files),
                    Whose::Guest(member) => {
                        let mut guests = repo.guests.iter();
                        guests.find(|guest| guest.member == *member).map(|guest| guest.files)
                    }
                };
                let count = branch.repos.iter().filter(asked).filter_map(count).sum();
                let step = Step::Send {
                    repos: repos(ids),
                    whose: whose.clone(),
                };
                self.step(spot, step, count, cx);
            }
            Act::Remove {
                repos: ids,
                member,
                name,
            } => {
                let question = Question::new(format!("Remove the folder of {name}?"))
                    .text(REMOVE_GUEST_TEXT)
                    .deletes("Remove the folder");
                let step = Step::RemoveGuest {
                    repos: repos(ids),
                    member: member.clone(),
                    name: name.clone(),
                };
                self.ask(question, spot, step, window, cx);
            }
            Act::Undo { repos: ids, files: n } => {
                let question = Question::new("Undo what your agent left?")
                    .text(undo_text(*n, &words::listed(&workspace.repo_names(ids))))
                    .deletes("Undo its changes");
                self.ask(question, spot, Step::Undo(repos(ids)), window, cx);
            }
            Act::StopAgent => self.step(spot, Step::StopAgent, 0, cx),
            Act::Fix(id) => self.step(spot, Step::Fix(repo(id)), 0, cx),
            Act::Stop(id) => {
                let question = Question::new("Stop fixing it?")
                    .text(STOP_TEXT)
                    .deletes("Put the files back");
                self.ask(question, spot, Step::StopFixing(repo(id)), window, cx);
            }
            Act::Done(id) => {
                let looks = self.looks.as_ref().filter(|looks| looks.repo == *id);
                let ticked = |looks: &Looks| {
                    looks
                        .files
                        .iter()
                        .filter(|(_, tick)| *tick)
                        .map(|(file, _)| file.clone())
                        .collect()
                };
                let looked: Vec<String> = looks.map(ticked).unwrap_or_default();
                self.step(spot, Step::Fixed { repo: repo(id), looked }, 0, cx);
            }
        }
    }

    fn ask(&self, question: Question, spot: Spot, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        question.ask(window, cx, move |_, cx| {
            view.update(cx, |this, cx| this.step(spot, step.clone(), 0, cx)).ok();
        });
    }

    // ---------------------------------------------------------------- the head

    fn head(
        &self,
        workspace: &Workspace,
        branch: &Branch,
        narrow: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = {
            let state = self.state.clone();
            parts::icon_button("branch-back", icons::chevron_left(), "All branches").on_click(move |_, _, cx| {
                state.update(cx, |state, cx| state.select_workspace_part(WorkspacePart::Branches, cx))
            })
        };
        let names: Vec<String> = branch
            .repos
            .iter()
            .map(|repo| workspace.repo_name(&repo.repo).to_string())
            .collect();
        let facts: SharedString = format!("{} · made by {}", names.join(" · "), words::maker(workspace, branch)).into();
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme::SM)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::HEADING)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .child(format!("#{}", branch.name)),
            )
            .child(
                div()
                    .id("branch-facts")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(facts.clone())
                    .tooltip(wide_tip(facts)),
            );
        let may = workspace.takes_part();
        let mut buttons: Vec<AnyElement> = Vec::new();
        if may && branch.is_open() {
            let (data, id, text) = (self.data.clone(), workspace.id.clone(), format!("#{} ", branch.name));
            let ask = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                data.update(cx, |data, cx| data.write(&id, text.clone(), cx));
            };
            buttons.push(match narrow {
                true => parts::icon_button("branch-ask", icons::bot(), "Ask an agent")
                    .on_click(ask)
                    .into_any_element(),
                false => parts::head_button("branch-ask")
                    .icon(parts::head_icon(icons::bot()))
                    .label("Ask an agent")
                    .on_click(ask)
                    .into_any_element(),
            });
            buttons.push(
                parts::head_button("branch-pull")
                    .icon(parts::head_icon(icons::pull_request()))
                    .label("Pull request…")
                    .on_click(page::asks(
                        &self.data,
                        Ask::PullRequest {
                            workspace: workspace.id.clone(),
                            branch: branch.id.clone(),
                        },
                    ))
                    .into_any_element(),
            );
        }
        if may {
            buttons.push(self.menu(workspace, branch, cx));
        }
        v_flex()
            .w_full()
            .flex_none()
            .px(parts::PAGE_INSET)
            .pt(theme::MD)
            .pb(theme::SM)
            .gap(theme::XS)
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(back.flex_none())
                    .child(title)
                    .child(h_flex().flex_none().gap(theme::XS).children(buttons)),
            )
            .children(self.pulls(workspace, branch, p, cx))
            .into_any_element()
    }

    /// What is done with the branch as a whole, and with the own copy.
    fn menu(&self, workspace: &Workspace, branch: &Branch, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let listening = self.data.read(cx).listening();
        let missing: Vec<(Repo, bool)> = workspace
            .repos
            .iter()
            .filter(|repo| branch.repo(&repo.id).is_none())
            .map(|repo| {
                let has = words::somebody_has(workspace, &repo.id, listening);
                (
                    Repo {
                        id: repo.id.clone(),
                        name: repo.name.clone(),
                    },
                    has,
                )
            })
            .collect();
        let copies: Vec<Repo> = words::own_folders(branch)
            .into_iter()
            .map(|(id, _)| Repo {
                name: workspace.repo_name(&id).into(),
                id,
            })
            .collect();
        let (name, open, busy) = (branch.name.clone(), branch.is_open(), self.busy.is_some());
        parts::icon_button("branch-more", icons::more(), "Repositories, my copy, close")
            .dropdown_menu(move |menu, _, _| {
                let does = |step: Step| {
                    let view = view.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.step(Spot::Top, step.clone(), 0, cx));
                    }
                };
                let asks = |question: Question, step: Step| {
                    let view = view.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            this.ask(question.clone(), Spot::Top, step.clone(), window, cx)
                        });
                    }
                };
                let mut menu = menu;
                if open {
                    for (repo, has) in &missing {
                        let label = match has {
                            true => format!("Add {} to this branch", repo.name),
                            false => format!("Add {}: nobody online has it", repo.name),
                        };
                        let item = PopupMenuItem::new(label).disabled(!has || busy);
                        menu = menu.item(item.on_click(does(Step::Add(repo.clone()))));
                    }
                }
                if !copies.is_empty() {
                    let question = Question::new(format!("Remove your copy of #{name}?"))
                        .text(REMOVE_TEXT)
                        .deletes("Remove my copy");
                    let item = PopupMenuItem::new("Remove my copy…").disabled(busy);
                    menu = menu.item(item.on_click(asks(question, Step::RemoveCopy(copies.clone()))));
                }
                if open {
                    let question = Question::new(format!("Close #{name}?"))
                        .text(CLOSE_TEXT)
                        .deletes("Close branch");
                    let item = PopupMenuItem::new("Close branch…").disabled(busy);
                    menu.separator().item(item.on_click(asks(question, Step::Close)))
                } else {
                    menu.item(
                        PopupMenuItem::new("Reopen branch")
                            .disabled(busy)
                            .on_click(does(Step::Reopen)),
                    )
                }
            })
            .into_any_element()
    }

    /// The pull requests of the branch, once there is one or one is being opened.
    fn pulls(&self, workspace: &Workspace, branch: &Branch, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let some = branch
            .repos
            .iter()
            .any(|repo| repo.pull.is_some() || words::publishing(branch, repo).is_some());
        // Nothing arrives here any more: how far they were then says nothing.
        if !some || workspace.removed {
            return Vec::new();
        }
        let listening = self.data.read(cx).listening();
        let row = || {
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(theme::SM)
                .pl(theme::XL)
                .text_size(theme::LABEL)
                .text_color(p.dim)
        };
        // One that is being opened, or did not open, has a line of its own.
        let shown = |repo: &&BranchRepo| repo.pull.is_some() || words::publishing(branch, repo).is_none();
        let each: Vec<AnyElement> = branch
            .repos
            .iter()
            .filter(shown)
            .map(|repo| {
                let name = workspace.repo_name(&repo.repo);
                match &repo.pull {
                    Some(pull) => pull_link(name, pull),
                    None => div().child(format!("{name}: none yet")).into_any_element(),
                }
            })
            .collect();
        let mut lines = Vec::new();
        if !each.is_empty() {
            lines.push(row().children(each).into_any_element());
        }
        for repo in &branch.repos {
            let name = workspace.repo_name(&repo.repo);
            let id = SharedString::from(format!("branch-push-{}", repo.repo));
            let publishing = words::publishing(branch, repo);
            if publishing.is_some_and(|publishing| publishing.state == "working") {
                let what = if repo.pull.is_some() {
                    "Pushing"
                } else {
                    "Opening a pull request in"
                };
                lines.push(row().child(format!("{what} {name}…")).into_any_element());
                continue;
            }
            let push = |label: &'static str, cx: &mut Context<Self>| {
                let repo = Repo {
                    id: repo.repo.clone(),
                    name: name.into(),
                };
                Button::new(id.clone())
                    .label(label)
                    .dense()
                    .rounded(theme::RADIUS_BUTTON)
                    .disabled(self.busy.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.step(Spot::Top, Step::Push(repo.clone()), 0, cx)))
            };
            let pull = repo.pull.as_ref().filter(|pull| pull.state == pull::OPEN);
            if let Some(publishing) = publishing {
                let why = plain_refusal(publishing.why.as_deref().unwrap_or("it did not work"), &[]);
                // Without a pull request the dialog has the title and the text once more.
                let again = match pull {
                    // The push that failed was this computer's, whoever opened the pull request.
                    Some(_) => Some(push("Try again", cx)),
                    None => Some(
                        Button::new(id.clone())
                            .label("Try again")
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(page::asks(
                                &self.data,
                                Ask::PullRequest {
                                    workspace: workspace.id.clone(),
                                    branch: branch.id.clone(),
                                },
                            )),
                    ),
                };
                let again = again.filter(|_| workspace.takes_part());
                // The reason can be longer than the page is wide: it is read whole, in more lines.
                let line = row()
                    .flex_nowrap()
                    .items_start()
                    .text_color(p.bad)
                    .child(div().min_w_0().child(format!("{name}: {why}")))
                    .children(again.map(|again| div().flex_none().child(again)));
                lines.push(line.into_any_element());
            } else if let Some(pull) = pull.filter(|pull| pull.behind > 0) {
                let (words, here) = behind_words(workspace, repo, pull, listening);
                let line = row()
                    .flex_nowrap()
                    .items_start()
                    .child(div().min_w_0().child(words))
                    .children(here.then(|| div().flex_none().child(push("Push", cx))));
                lines.push(line.into_any_element());
            }
        }
        lines
    }

    // ---------------------------------------------------------------- lines with buttons

    fn line(
        &self,
        at: (Spot, usize),
        line: &Line,
        workspace: &Arc<Workspace>,
        branch: &Branch,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (spot, ix) = at;
        let buttons: Vec<AnyElement> = line
            .acts
            .iter()
            .enumerate()
            .map(|(n, act)| {
                let (label, main) = act_words(act);
                let (act, workspace, id) = (act.clone(), workspace.clone(), branch.id.clone());
                // What only shows something is there while a step is on its way too.
                let waits = self.busy.is_some() && !matches!(act, Act::Show(_));
                Button::new(SharedString::from(format!("branch-act-{spot:?}-{ix}-{n}")))
                    .label(label)
                    .dense()
                    .rounded(theme::RADIUS_BUTTON)
                    .when(main, |button| button.primary())
                    .disabled(waits)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(branch) = workspace.branch(&id) {
                            this.act(spot, &act, &workspace, branch, window, cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        h_flex()
            .w_full()
            .min_h(theme::BUTTON_SMALL)
            .gap(theme::MD)
            .child(
                div()
                    .id(SharedString::from(format!("branch-line-{spot:?}-{ix}")))
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::CAPTION)
                    .text_color(p.ink)
                    .child(line.text.clone())
                    .when_some(line.tip.clone(), |s, tip| s.tooltip(wide_tip(tip))),
            )
            .child(h_flex().flex_none().gap(theme::XS).children(buttons))
            .into_any_element()
    }

    /// What is on its way, or what came of the last step, in one place of the page.
    fn told(&self, spot: Spot, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text = |text: &str, color: gpui::Hsla| {
            div()
                .w_full()
                .min_w_0()
                .text_size(theme::CAPTION)
                .text_color(color)
                .child(text.to_string())
                .into_any_element()
        };
        if let Some(busy) = self
            .busy
            .as_ref()
            .filter(|busy| busy.spot == spot && Some(&busy.of) == self.shown.as_ref())
        {
            return vec![
                h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(widgets::state_dot("branch-busy", DotState::Working, p))
                    .child(text(&busy.said, p.dim))
                    .into_any_element(),
            ];
        }
        let Some((_, outcome)) = self.news.as_ref().filter(|(at, _)| *at == spot) else {
            return Vec::new();
        };
        let done = outcome.done.iter().map(|line| text(line, p.ink));
        let left = outcome.left.iter().map(|line| text(line, p.warn));
        let refused = outcome.refused.iter().map(|line| text(line, p.bad));
        let lines: Vec<AnyElement> = done.chain(left).chain(refused).collect();
        if lines.is_empty() {
            return lines;
        }
        let close = parts::row_button(("branch-told-close", spot as usize), icons::close(), "Close").on_click(
            cx.listener(|this, _, _, cx| {
                this.news = None;
                cx.notify();
            }),
        );
        vec![
            h_flex()
                .w_full()
                .items_start()
                .gap(theme::MD)
                .child(v_flex().flex_1().min_w_0().gap(px(2.)).children(lines))
                .child(div().flex_none().child(close))
                .into_any_element(),
        ]
    }

    /// The files without marks: each is ticked once the person looked at it.
    fn looks(&self, repo: &str, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let looks = self.looks.as_ref().filter(|looks| looks.repo == repo)?;
        let rows = looks.files.iter().enumerate().map(|(ix, (file, tick))| {
            Checkbox::new(("branch-looked", ix))
                .label(file.clone())
                .checked(*tick)
                .on_click(cx.listener(move |this, tick: &bool, _, cx| {
                    if let Some(file) = this.looks.as_mut().and_then(|looks| looks.files.get_mut(ix)) {
                        file.1 = *tick;
                    }
                    cx.notify();
                }))
        });
        Some(
            v_flex()
                .w_full()
                .gap(theme::XS)
                .text_size(theme::CAPTION)
                .text_color(p.ink)
                .child("These files cannot have marks. Look at each in the folder, and tick it when it is right.")
                .children(rows)
                .into_any_element(),
        )
    }

    fn troubles(
        &self,
        workspace: &Arc<Workspace>,
        branch: &Branch,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let troubles = words::troubles(workspace, branch);
        let each = troubles.iter().enumerate().map(|(ix, trouble)| {
            let line = self.line((Spot::Top, ix), &trouble.line, workspace, branch, p, cx);
            let fixes = trouble.line.acts.iter().any(|act| matches!(act, Act::Done(_)));
            let looks = if fixes { self.looks(&trouble.repo, p, cx) } else { None };
            match trouble.line.warn {
                false => line,
                true => widgets::banner(Tone::Warn, p)
                    .child(v_flex().flex_1().min_w_0().gap(theme::SM).child(line).children(looks))
                    .into_any_element(),
            }
        });
        each.collect()
    }

    // ---------------------------------------------------------------- whose changes

    fn people(&self, workspace: &Workspace, branch: &Branch, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.of(cx);
        let people = words::people(workspace, branch, &chosen);
        let chips = people.into_iter().enumerate();
        let chips: Vec<AnyElement> = chips
            .map(|(ix, person)| self.chip(ix, person, &chosen, p, cx))
            .collect();
        let at = self.changes.read(cx).known().at().map(|at| fresh(at, unix_now()));
        h_flex()
            .w_full()
            .items_start()
            .gap(theme::MD)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap(theme::ICON_GAP)
                    .children(chips),
            )
            .children(at.map(|at| {
                h_flex()
                    .flex_none()
                    .h(theme::BUTTON_SMALL)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(at)
            }))
            .into_any_element()
    }

    fn chip(&self, ix: usize, person: Person, chosen: &Of, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let is = person.of == *chosen;
        let (hover, of) = (p.hover, person.of.key());
        let tip = person_tip(&person);
        parts::chip_box()
            .id(("branch-person", ix))
            .h(theme::BUTTON_SMALL)
            .px(theme::SM)
            .border_1()
            .cursor_pointer()
            .when(is, |s| s.bg(p.accent_soft).border_color(p.accent).text_color(p.ink))
            .when(!is, |s| {
                s.border_color(p.hairline).text_color(p.dim).hover(move |s| s.bg(hover))
            })
            .children(
                person
                    .works
                    .then(|| widgets::state_dot(("branch-works", ix), DotState::Working, p)),
            )
            .child(person.name)
            .children((person.files > 0).then(|| {
                div()
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(widgets::n(person.files))
            }))
            .when_some(tip, |s, tip| s.tooltip(wide_tip(tip)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some((workspace, branch)) = this.shown.clone() {
                    let of = of.clone();
                    this.state.update(cx, |state, cx| {
                        state.open_branch(&workspace, &branch, Of::from_key(&of), cx)
                    });
                }
            }))
            .into_any_element()
    }

    // ---------------------------------------------------------------- the parts under the head

    /// What a viewer sees: how much there is in each repository.
    fn numbers(&self, workspace: &Workspace, branch: &Branch, p: &Palette) -> AnyElement {
        let rows = branch.repos.iter().map(|repo| {
            let left = v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(theme::MESSAGE)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(workspace.repo_name(&repo.repo).to_string()),
                )
                .child(div().text_size(theme::LABEL).text_color(p.dim).child(format!(
                    "{} · {}",
                    files(repo.files),
                    widgets::counted(repo.ahead, "commit")
                )));
            page::list_line(left, None).into_any_element()
        });
        div()
            .id("branch-numbers")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(theme::READING_WIDTH)
                    .gap(theme::SM)
                    .child(parts::card_rows(rows.collect(), p))
                    .child(
                        div()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .child(if workspace.removed {
                                words::REMOVED
                            } else {
                                words::VIEWER
                            }),
                    ),
            )
            .into_any_element()
    }

    /// The bar under the changes: the own copy and that of the own agent.
    fn foot(
        &self,
        workspace: &Arc<Workspace>,
        branch: &Branch,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut lines: Vec<AnyElement> = Vec::new();
        if !branch.is_open() {
            lines.push(
                div()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(words::closed(workspace))
                    .into_any_element(),
            );
        }
        // Who works here now, with the way to stop it: this is the person's computer.
        let works = workspace.core.iter().flat_map(|core| &core.works);
        let works = works.filter(|work| work.branch.as_deref() == Some(branch.id.as_str()));
        lines.extend(works.map(|work| works_line(&self.data, workspace, work, true, p, cx)));
        let mut own = words::own(workspace, branch, self.data.read(cx).listening());
        own.extend(words::guests(workspace, branch));
        for (ix, line) in own.iter().enumerate() {
            let drawn = self.line((Spot::Foot, ix), line, workspace, branch, p, cx);
            lines.push(match line.warn {
                false => drawn,
                true => h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(icons::dense::alert().size(px(12.)).flex_none().text_color(p.warn))
                    .child(div().flex_1().min_w_0().child(drawn))
                    .into_any_element(),
            });
        }
        lines.extend(self.told(Spot::Foot, p, cx));
        (!lines.is_empty()).then(|| {
            v_flex()
                .w_full()
                .flex_none()
                .px(parts::PAGE_INSET)
                .py(theme::SM)
                .gap(theme::SM)
                .border_t_1()
                .border_color(p.hairline)
                .bg(p.surface)
                .children(lines)
                .into_any_element()
        })
    }

    /// The repositories of the branch that are on the computer of another member: there is nothing
    /// to connect and no copy to make, the agents work there.
    fn there(&self, workspace: &Workspace, branch: &Branch, p: &Palette) -> Vec<AnyElement> {
        let line = |text: String| {
            div()
                .w_full()
                .text_size(theme::CAPTION)
                .text_color(p.ink)
                .child(text)
                .into_any_element()
        };
        words::there(workspace, branch).into_iter().map(line).collect()
    }

    /// The repositories of the branch that are not on this computer, with the way to connect them.
    fn not_here(&self, workspace: &Workspace, branch: &Branch, p: &Palette) -> Option<AnyElement> {
        let text = words::not_here(workspace, branch)?;
        let (state, id) = (self.state.clone(), workspace.id.clone());
        let connect = Button::new("branch-connect")
            .label("Connect…")
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.open_workspace(id.clone(), WorkspacePart::Repositories, cx)
                })
            });
        Some(
            h_flex()
                .w_full()
                .gap(theme::SM)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(div().min_w_0().child(text))
                .child(div().flex_none().child(connect))
                .into_any_element(),
        )
    }
}

impl Render for BranchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(workspace) = self.data.read(cx).shown_workspace(cx) else {
            return div().size_full().into_any_element();
        };
        let id = self.state.read(cx).place.open_branch().map(String::from);
        let Some(branch) = id.as_deref().and_then(|id| workspace.branch(id)) else {
            let state = self.state.clone();
            let all = Button::new("branch-all")
                .label("All branches")
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| state.select_workspace_part(WorkspacePart::Branches, cx))
                });
            let text = "It was closed more than 30 days ago, or it is in another workspace.";
            return page::sentence(
                "This branch is not listed",
                text.into(),
                Some(all.into_any_element()),
                &p,
            );
        };
        let width = style::page_width(window, cx);
        let head = self.head(&workspace, branch, width < NARROW, &p, cx);
        let mut body = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .px(parts::PAGE_INSET)
            .pb(theme::SM)
            .gap(theme::SM);
        let top = self.told(Spot::Top, &p, cx);
        body = body.children(self.troubles(&workspace, branch, &p, cx)).children(top);
        if !workspace.takes_part() {
            let numbers = self.numbers(&workspace, branch, &p);
            body = body.child(div().w_full().flex_1().min_h_0().child(numbers));
        } else {
            self.changes.update(cx, |changes, cx| changes.set_width(width, cx));
            body = body
                .child(self.people(&workspace, branch, &p, cx))
                .children(self.there(&workspace, branch, &p))
                .children(self.not_here(&workspace, branch, &p))
                .child(div().w_full().flex_1().min_h_0().child(self.changes.clone()));
        }
        let foot = self.foot(&workspace, branch, &p, cx);
        v_flex()
            .size_full()
            .child(head)
            .child(body)
            .children(foot)
            .into_any_element()
    }
}

// ------------------------------------------------------------------------------------------
// Words of the page
// ------------------------------------------------------------------------------------------

/// The words of a button, and whether it is the main one of its line.
fn act_words(act: &Act) -> (&'static str, bool) {
    match act {
        Act::Copy(_) => ("Work on it here", true),
        Act::Show(_) => ("Show in Finder", false),
        Act::Send { whose: Whose::Mine, .. } => ("Send my changes", true),
        Act::Send { .. } => ("Send them", false),
        Act::Remove { .. } => ("Remove…", false),
        Act::Undo { .. } => ("Undo…", false),
        Act::StopAgent => ("Stop", false),
        Act::Fix(_) => ("Fix by hand", true),
        Act::Stop(_) => ("Stop…", false),
        Act::Done(_) => ("Done", true),
    }
}

/// Asked before what the own agent left is given up. The engine keeps it in one commit until the
/// next time, for somebody who knows git: the page has no way back and promises none.
fn undo_text(count: i64, repos: &str) -> String {
    format!(
        "What your agent changed in {} of {repos} is undone. Nobody else has it.",
        files(count)
    )
}

/// "2 commits are not in pull request #12 of web yet.", with who pushes them, and whether that is
/// somebody here: who opened it, and anybody once that member left or has the repository no more.
fn behind_words(workspace: &Workspace, repo: &BranchRepo, pull: &Pull, listening: bool) -> (String, bool) {
    let name = workspace.repo_name(&repo.repo);
    let commits = match pull.behind {
        1 => "1 commit is".to_string(),
        n => format!("{n} commits are"),
    };
    let text = format!("{commits} not in pull request #{} of {name} yet.", pull.number);
    let here = workspace.takes_part() && repo.connected;
    if pull.mine {
        return (text, here);
    }
    // Of somebody who left the engine has no name any more.
    let by = pull.by_name.trim();
    let has = |id: &str| {
        workspace
            .repo(&repo.repo)
            .is_some_and(|repo| repo.here.iter().any(|here| here == id))
    };
    let why = match workspace.member(&pull.by).filter(|member| !member.left) {
        None if by.is_empty() => "Who opened it is not in the workspace any more.".to_string(),
        None => format!("{by} opened it and is not in the workspace any more."),
        // Of a computer that is away it is not known, and of none while the own link is off.
        Some(member) if listening && member.state == presence::ONLINE && !has(&member.id) => {
            format!("{by} opened it, and {name} is not connected on that computer any more.")
        }
        Some(_) => {
            let them = if pull.behind == 1 { "it" } else { "them" };
            return (format!("{text} {by}'s computer pushes {them}."), false);
        }
    };
    (format!("{text} {why}"), here)
}

/// The pull request of a repository. Its address comes from another computer: only one of the web
/// is opened.
fn pull_link(repo: &str, pull: &Pull) -> AnyElement {
    let words = words::pull_words(repo, pull);
    let Some(url) = web_address(pull.url.as_deref()) else {
        return div().child(words).into_any_element();
    };
    Button::new(SharedString::from(format!("branch-pull-{repo}")))
        .label(words)
        .icon(gpui_component::IconName::ExternalLink)
        .ghost()
        .dense()
        .rounded(theme::RADIUS_BUTTON)
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

/// An address the browser may open.
pub fn web_address(url: Option<&str>) -> Option<String> {
    url.filter(|url| url.starts_with("https://")).map(String::from)
}

/// What somebody does, over the name.
fn person_tip(person: &Person) -> Option<String> {
    let is = if person.files == 1 { "is" } else { "are" };
    let not_sent = (person.files > 0).then(|| format!("{} {is} not sent yet.", files(person.files)));
    let works = person.works.then(|| "Changes files right now.".to_string());
    let tip: Vec<String> = works.into_iter().chain(not_sent).collect();
    match person.of {
        Of::Together => Some("What everybody sent".into()),
        _ => (!tip.is_empty()).then(|| tip.join(" ")),
    }
}

/// How old the changes on the page are: "now", "3 s ago", "2 min ago", then the time.
pub fn fresh(at: i64, now: i64) -> String {
    match (now - at).max(0) {
        0 | 1 => "now".into(),
        s @ 2..=59 => format!("{s} s ago"),
        s @ 60..=3599 => format!("{} min ago", s / 60),
        _ => widgets::when_short(at, now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_that_are_not_pushed_say_who_can() {
        let pull = |behind, mine| Pull {
            number: 12,
            behind,
            mine,
            by: "saraa".into(),
            by_name: "Saraa".into(),
            ..Default::default()
        };
        // Saraa's computer is `state` and has the repositories `here`.
        let shop = |state: &str, left: bool, here: &[&str]| -> Workspace {
            serde_json::from_value(serde_json::json!({
                "id": "w_1", "role": "participant", "me": "bat",
                "repos": [{ "id": "r_web", "name": "web", "here": here }],
                "members": [{ "id": "saraa", "name": "Saraa", "state": state, "left": left }],
            }))
            .unwrap()
        };
        let mut web = BranchRepo {
            repo: "r_web".into(),
            connected: true,
            ..Default::default()
        };
        let there = shop("online", false, &["saraa"]);
        let not_in = "2 commits are not in pull request #12 of web yet.";
        assert_eq!(
            behind_words(&there, &web, &pull(2, true), true),
            (not_in.to_string(), true)
        );
        let pushes = "1 commit is not in pull request #12 of web yet. Saraa's computer pushes it.";
        let waits = (pushes.to_string(), false);
        assert_eq!(behind_words(&there, &web, &pull(1, false), true), waits);
        // What a computer that is away has is not known: it pushes when it is back.
        for (state, listening) in [("away", true), ("online", false)] {
            let away = shop(state, false, &[]);
            assert_eq!(behind_words(&away, &web, &pull(1, false), listening), waits, "{state}");
        }
        // It cannot: nobody is told to wait for it, and who is here can push.
        let (without, here) = behind_words(&shop("online", false, &["bat"]), &web, &pull(1, false), true);
        assert!(without.ends_with("Saraa opened it, and web is not connected on that computer any more."));
        assert!(here);
        let gone = shop("away", true, &[]);
        let left = format!("{not_in} Saraa opened it and is not in the workspace any more.");
        assert_eq!(behind_words(&gone, &web, &pull(2, false), true), (left.clone(), true));
        // The engine has no name of somebody who left: no sentence begins with "'s computer".
        let nameless = Pull {
            by_name: String::new(),
            ..pull(1, false)
        };
        let (text, _) = behind_words(&gone, &web, &nameless, true);
        assert!(
            text.ends_with("yet. Who opened it is not in the workspace any more."),
            "{text}"
        );
        // Without the repository there is nothing to push from.
        web.connected = false;
        assert_eq!(behind_words(&gone, &web, &pull(2, false), true), (left, false));
    }

    #[test]
    fn only_an_address_of_the_web_is_opened() {
        let page = "https://github.com/example/shop-web/pull/12";
        assert_eq!(web_address(Some(page)).as_deref(), Some(page));
        for other in [
            "file:///etc/passwd",
            "http://example.test/",
            "javascript:alert(1)",
            "ssh://x",
            "",
        ] {
            assert_eq!(web_address(Some(other)), None, "{other}");
        }
        assert_eq!(web_address(None), None);
    }

    #[test]
    fn what_cannot_be_taken_back_says_so() {
        assert_eq!(
            undo_text(3, "web"),
            "What your agent changed in 3 files of web is undone. Nobody else has it."
        );
        assert!(STOP_TEXT.contains("is gone") && STOP_TEXT.contains("Everything else in your copy stays"));
        // A picture goes back too, though the box above says that it cannot have marks.
        assert!(STOP_TEXT.starts_with("All files of this conflict") && STOP_TEXT.contains("those without marks too"));
        assert!(CLOSE_TEXT.contains("The copies stay"));
        // Packages and built files go, and so does what else somebody told git to ignore.
        assert!(REMOVE_TEXT.contains("and with it the files that git ignores"));
        assert!(COPY_TEXT.contains("also before you send it"));
    }

    #[test]
    fn a_file_that_was_looked_at_keeps_its_tick() {
        let files = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let mut looks = Looks::after(None, "r_web".into(), files(&["logo.png", "old.css"])).unwrap();
        assert!(looks.files.iter().all(|(_, tick)| !tick), "nobody looked yet");
        looks.files[0].1 = true;
        // Done was too early: the other one is still open.
        let again = Looks::after(Some(looks), "r_web".into(), files(&["logo.png", "old.css"])).unwrap();
        assert_eq!(
            again.files,
            [("logo.png".to_string(), true), ("old.css".to_string(), false)]
        );
        // The fix of another repository has files of its own.
        let api = Looks::after(Some(again), "r_api".into(), files(&["logo.png"])).unwrap();
        assert_eq!((api.repo.as_str(), api.files[0].1), ("r_api", false));
        assert!(
            Looks::after(Some(api), "r_api".into(), Vec::new()).is_none(),
            "it is over"
        );
    }

    #[test]
    fn the_age_of_what_is_shown_is_short() {
        let ages = [(0, "now"), (3, "3 s ago"), (59, "59 s ago"), (130, "2 min ago")];
        for (age, words) in ages {
            assert_eq!(fresh(10_000 - age, 10_000), words);
        }
        assert_eq!(fresh(10_005, 10_000), "now", "a clock that is a little ahead");
    }

    #[test]
    fn a_name_says_what_somebody_does() {
        let person = |works, files| Person {
            of: Of::Mine,
            name: "You".into(),
            works,
            files,
        };
        assert_eq!(
            person_tip(&person(true, 3)).as_deref(),
            Some("Changes files right now. 3 files are not sent yet.")
        );
        assert_eq!(
            person_tip(&person(false, 1)).as_deref(),
            Some("1 file is not sent yet.")
        );
        assert_eq!(person_tip(&person(false, 0)), None);
    }
}

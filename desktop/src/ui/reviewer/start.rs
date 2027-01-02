//! Starting a review: the project, what of it (a pull request, two branches, commits, or the work
//! in a worktree) and an optional hint for the agent.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use serde_json::Value;

use super::{ReviewData, checks};
use crate::api::providers::{Route, Use};
use crate::api::reviewer::{Target, Targets};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::column;
use crate::ui::composer::Unsent;
use crate::ui::projects::style;
use crate::ui::providers::{Auto, Picker, blocked};
use crate::ui::{composer, icons, parts, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    PullRequest,
    Branches,
    Commits,
    Worktree,
}

impl Kind {
    const ALL: [Self; 4] = [Self::PullRequest, Self::Branches, Self::Commits, Self::Worktree];

    fn label(self) -> &'static str {
        match self {
            Self::PullRequest => "Pull request",
            Self::Branches => "Branches",
            Self::Commits => "Commits",
            Self::Worktree => "Worktree",
        }
    }
}

/// What is chosen; cleared when the project changes.
#[derive(Debug, Clone, Default, PartialEq)]
struct Choice {
    pr: Option<i64>,
    /// The branch the work goes into, and the branch with the work.
    base: Option<String>,
    head: Option<String>,
    /// The newest commit, and the one before the first that is reviewed.
    newest: Option<usize>,
    oldest: Option<usize>,
    worktree: Option<String>,
}

impl Choice {
    /// What the row "Review" of an issue asks for: its open pull request, else its worktree.
    fn of_issue(pull_request: Option<i64>, worktree: Option<&str>) -> (Kind, Self) {
        match (pull_request, worktree) {
            (Some(number), _) => (
                Kind::PullRequest,
                Self {
                    pr: Some(number),
                    ..Self::default()
                },
            ),
            (None, Some(path)) => (
                Kind::Worktree,
                Self {
                    worktree: Some(path.to_string()),
                    ..Self::default()
                },
            ),
            (None, None) => (Kind::default(), Self::default()),
        }
    }

    /// The API's target, once the choice is complete.
    fn target(&self, kind: Kind, targets: &Targets) -> Option<Value> {
        match kind {
            Kind::PullRequest => self.pr.map(Target::pr),
            Kind::Branches => {
                let base = self.base.as_ref().or(targets.default_branch.as_ref())?;
                let head = self.head.as_ref()?;
                (base != head).then(|| Target::branches(base, head))
            }
            Kind::Commits => {
                let (newest, oldest) = self.range()?;
                let sha = |ix: usize| targets.commits.get(ix).map(|c| c.sha.as_str());
                // The commit before the oldest one; `^` where the list ends.
                let base = format!("{}^", sha(oldest)?);
                Some(Target::commits(&base, sha(newest)?))
            }
            Kind::Worktree => self.worktree.as_deref().map(Target::worktree),
        }
    }

    /// The chosen rows of the commit list, newest first (the list is newest first too).
    fn range(&self) -> Option<(usize, usize)> {
        let newest = self.newest?;
        Some((newest, self.oldest.unwrap_or(newest)))
    }

    /// A click on a commit: the first one alone, a second one spans up to it, a third starts over.
    fn pick_commit(&mut self, ix: usize) {
        match (self.newest, self.oldest) {
            (Some(first), None) if first != ix => {
                self.newest = Some(first.min(ix));
                self.oldest = Some(first.max(ix));
            }
            _ => {
                self.newest = Some(ix);
                self.oldest = None;
            }
        }
    }
}

/// What the sidebar has chosen: a project, and the repository of it that can be reviewed.
type Followed = (SharedString, Option<SharedString>);

/// The page that starts a review.
pub struct StartView {
    state: Entity<AppState>,
    data: Entity<ReviewData>,
    project: Option<SharedString>,
    /// The project of the sidebar this page took last: another one there is taken again.
    followed: Option<Followed>,
    /// The number of the wish of an issue's page that was taken last ([`ReviewOf`]).
    wished: u64,
    kind: Kind,
    choice: Choice,
    /// The model chosen for the next review; `None`: the rules decide.
    pick: Option<Use>,
    note: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl StartView {
    pub fn new(state: Entity<AppState>, data: Entity<ReviewData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let note = composer::input("Anything it should look at first? (optional)", window, cx);
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.subscribe_in(&data, window, |this, _, unsent: &Unsent, window, cx| {
                if unsent.to.is_none() {
                    unsent.give_back(&this.note, window, cx);
                }
            }),
            cx.subscribe_in(&note, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.start(window, cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            data,
            project: None,
            followed: None,
            wished: 0,
            kind: Kind::default(),
            choice: Choice::default(),
            pick: None,
            note,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Takes the project that is chosen in the sidebar, each time another one is chosen there;
    /// between two such choices the page's own choice stands. With all projects shown, the
    /// first time, it takes the first project there is. A folder without a repository leaves it
    /// with none: a review of another project is not what was asked for.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.place.is_reviews() {
            let there = |p: &&crate::api::projects::Project| !p.missing && p.is_repository();
            let id = |p: &crate::api::projects::Project| SharedString::from(p.id.clone());
            let chosen = state
                .current_project()
                .map(|project| (id(project), state.current_repository().filter(there).map(id)));
            let first = || state.projects_sorted().into_iter().find(there).map(id);
            let project = next(&self.followed, &chosen, self.project.is_some(), first);
            if state.projects.is_some() {
                self.followed = chosen;
            }
            // An issue's page asked for a review of its work: its project, and its pull request
            // or worktree chosen. Taken once; what the user picks after it stands.
            let wish = state.review_of.clone().filter(|wish| wish.serial != self.wished);
            match project {
                Some(Some(project)) => self.choose_project(project, cx),
                Some(None) => (self.project, self.choice) = (None, Choice::default()),
                None => {}
            }
            if let Some(wish) = wish {
                self.wished = wish.serial;
                self.choose_project(wish.project.clone(), cx);
                (self.kind, self.choice) = Choice::of_issue(wish.pull_request, wish.worktree.as_deref());
            }
        }
        cx.notify();
    }

    fn choose_project(&mut self, id: SharedString, cx: &mut Context<Self>) {
        if self.project.as_ref() == Some(&id) {
            return;
        }
        self.data.update(cx, |data, cx| data.load_targets(&id, cx));
        self.project = Some(id);
        self.choice = Choice::default();
        cx.notify();
    }

    fn target(&self, cx: &Context<Self>) -> Option<Value> {
        let targets = self.data.read(cx).targets.value.clone()?;
        self.choice.target(self.kind, &targets)
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(project), Some(target)) = (self.project.clone(), self.target(cx)) else {
            return;
        };
        if self.data.read(cx).starting || self.blocked(cx).is_some() {
            return;
        }
        let (note, pick) = (composer::text(&self.note, cx), self.pick.clone());
        composer::clear(&self.note, window, cx);
        self.data
            .update(cx, |data, cx| data.start(&project, target, pick, note, cx));
    }

    /// What reviews a change of the project when no model is chosen here.
    fn route(&self, cx: &Context<Self>) -> Route {
        let status = self.data.read(cx).in_project.value.as_ref();
        status.map(|s| s.route.clone()).unwrap_or_default()
    }

    /// Why nothing can review. A chosen model is the daemon's to refuse.
    fn blocked(&self, cx: &Context<Self>) -> Option<String> {
        self.route(cx).error.filter(|_| self.pick.is_none())
    }

    // ---------------------------------------------------------------- parts

    fn project_button(&self, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let name = self
            .project
            .as_ref()
            .and_then(|id| state.project(id))
            .map_or_else(|| "Choose a project".to_string(), |p| p.name.clone());
        let projects: Vec<(SharedString, String)> = state
            .projects_sorted()
            .into_iter()
            .filter(|p| !p.missing && p.is_repository())
            .map(|p| (p.id.clone().into(), state.known().full_name(p)))
            .collect();
        let (view, current) = (cx.entity(), self.project.clone());
        parts::head_button("review-project")
            .label(name)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                projects
                    .iter()
                    .fold(menu.scrollable(true).max_h(px(420.)), |menu, (id, name)| {
                        let (view, id) = (view.clone(), id.clone());
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(current.as_ref() == Some(&id))
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.choose_project(id.clone(), cx));
                                }),
                        )
                    })
            })
            .into_any_element()
    }

    fn branch_button(
        &self,
        (id, label): (&'static str, &'static str),
        value: Option<String>,
        branches: &[String],
        set: fn(&mut Choice) -> &mut Option<String>,
        p: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (view, branches, current) = (cx.entity(), branches.to_vec(), value.clone());
        v_flex()
            .gap(px(6.))
            .child(div().text_size(theme::LABEL).text_color(p.dim).child(label))
            .child(
                Button::new(id)
                    .label(value.unwrap_or_else(|| "Choose a branch".into()))
                    .dropdown_caret(true)
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .dropdown_menu(move |menu, _, _| {
                        branches
                            .iter()
                            .fold(menu.scrollable(true).max_h(px(420.)), |menu, branch| {
                                let (view, chosen) = (view.clone(), branch.clone());
                                menu.item(
                                    PopupMenuItem::new(branch.clone())
                                        .checked(current.as_ref() == Some(branch))
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |this, cx| {
                                                *set(&mut this.choice) = Some(chosen.clone());
                                                cx.notify();
                                            });
                                        }),
                                )
                            })
                    }),
            )
            .into_any_element()
    }

    /// A row that can be chosen.
    fn row(
        &self,
        id: SharedString,
        chosen: bool,
        pick: impl Fn(&mut Self) + 'static,
        p: &Palette,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = p.hover;
        h_flex()
            .id(id)
            .h(px(36.))
            .px(theme::MD)
            .gap(theme::SM)
            .rounded(theme::RADIUS_ROW)
            .text_size(theme::MESSAGE)
            .cursor_pointer()
            .when(chosen, |s| s.bg(p.list_active))
            .when(!chosen, |s| s.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                pick(this);
                cx.notify();
            }))
            .child(if chosen {
                Icon::new(IconName::Check)
                    .size(px(14.))
                    .text_color(p.accent)
                    .into_any_element()
            } else {
                div().flex_none().size(px(14.)).into_any_element()
            })
    }

    fn pull_requests(&self, targets: &Targets, p: &Palette, cx: &Context<Self>) -> AnyElement {
        if targets.prs.is_empty() {
            return hint(
                match &targets.error {
                    Some(error) => format!("No pull requests: {error}"),
                    None => "No open pull requests.".into(),
                },
                p,
            );
        }
        v_flex()
            .gap(px(2.))
            .children(targets.prs.iter().map(|pr| {
                let number = pr.number;
                let now = widgets::unix_now();
                self.row(
                    SharedString::from(format!("pr-{number}")),
                    self.choice.pr == Some(number),
                    move |this| this.choice.pr = Some(number),
                    p,
                    cx,
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(format!("#{number}")),
                )
                .child(div().flex_1().min_w_0().truncate().child(pr.title.clone()))
                .when(pr.draft, |s| s.child(quiet("Draft".into(), p)))
                .children(checks(&pr.checks, p).map(|(word, color)| {
                    h_flex()
                        .flex_none()
                        .gap(theme::ICON_GAP)
                        .child(div().size(style::DOT).rounded_full().bg(color))
                        .child(quiet(word.into(), p))
                }))
                .child(quiet(
                    format!("{} · {}", pr.author, widgets::ago(pr.updated_at, now)),
                    p,
                ))
            }))
            .into_any_element()
    }

    fn branches(&self, targets: &Targets, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let base = self.choice.base.clone().or(targets.default_branch.clone());
        h_flex()
            .px(theme::MD)
            .gap(theme::MD)
            .items_end()
            .child(self.branch_button(
                ("review-head", "Review"),
                self.choice.head.clone(),
                &targets.branches,
                |c| &mut c.head,
                p,
                cx,
            ))
            .child(div().pb(px(4.)).text_color(p.dim).child("into"))
            .child(self.branch_button(
                ("review-base", "Goes into"),
                base,
                &targets.branches,
                |c| &mut c.base,
                p,
                cx,
            ))
            .into_any_element()
    }

    fn commits(&self, targets: &Targets, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let now = widgets::unix_now();
        let range = self.choice.range();
        let mono = theme::mono(cx);
        v_flex()
            .gap(px(2.))
            .child(hint(
                "One click reviews a commit; a second click reviews everything between the two.",
                p,
            ))
            .children(targets.commits.iter().enumerate().map(|(ix, commit)| {
                self.row(
                    SharedString::from(format!("commit-{ix}")),
                    range.is_some_and(|(newest, oldest)| (newest..=oldest).contains(&ix)),
                    move |this| this.choice.pick_commit(ix),
                    p,
                    cx,
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono.clone())
                        .text_size(theme::MONO)
                        .text_color(p.dim)
                        .child(style::short_sha(&commit.sha).to_string()),
                )
                .child(div().flex_1().min_w_0().truncate().child(commit.subject.clone()))
                .child(quiet(widgets::ago(commit.at, now), p))
            }))
            .into_any_element()
    }

    fn worktrees(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let detail = self.data.read(cx).project.value.clone();
        let Some(detail) = detail else {
            return skeleton();
        };
        let worktrees = detail.worktrees.iter().filter(|w| !w.missing);
        v_flex()
            .gap(px(2.))
            .children(worktrees.map(|w| {
                let path = w.path.clone();
                let branch = match &w.branch {
                    Some(branch) => branch.clone(),
                    None => format!("detached at {}", style::short_sha(&w.head)),
                };
                let work = match (w.dirty, w.ahead_default) {
                    (0, 0) => "nothing new".to_string(),
                    (0, ahead) => widgets::counted(ahead, "commit"),
                    (dirty, 0) => format!("{} changed", widgets::counted(dirty, "file")),
                    (dirty, ahead) => format!(
                        "{}, {} changed",
                        widgets::counted(ahead, "commit"),
                        widgets::counted(dirty, "file")
                    ),
                };
                self.row(
                    SharedString::from(format!("worktree-{path}")),
                    self.choice.worktree.as_ref() == Some(&path),
                    move |this| this.choice.worktree = Some(path.clone()),
                    p,
                    cx,
                )
                .child(div().min_w_0().truncate().child(w.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(p.dim).child(branch))
                .child(quiet(work, p))
            }))
            .into_any_element()
    }

    fn picker(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let providers = self.data.read(cx).providers.read(cx);
        let view = cx.entity();
        Picker {
            id: "review-model".into(),
            providers: providers.list(),
            works: &["review"],
            chosen: self.pick.as_ref(),
            auto: Some(Auto::of(&[("Review", &self.route(cx))])),
            anchor: Anchor::BottomLeft,
        }
        .build(p, move |pick, _, cx| {
            view.update(cx, |this, cx| {
                this.pick = pick;
                cx.notify();
            });
        })
    }
}

/// What the page reviews when the sidebar went from `before` to `now`, each the project that is
/// chosen there with its repository; `None`: what it has stays. `first`: for all projects.
fn next(
    before: &Option<Followed>,
    now: &Option<Followed>,
    has_one: bool,
    first: impl FnOnce() -> Option<SharedString>,
) -> Option<Option<SharedString>> {
    match now {
        Some((_, repository)) => (before != now).then(|| repository.clone()),
        None => (!has_one).then(first),
    }
}

/// Why there is nothing to choose: `chosen` is the name of the project that is shown.
fn nothing_to_review(chosen: Option<&str>) -> String {
    match chosen {
        Some(name) => format!("{name} has no git repository, so there is no change to review in it."),
        None => "No project has a git repository. Open one with Open a project in the sidebar.".to_string(),
    }
}

/// A sentence in place of a list, or over it.
fn hint(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .px(theme::MD)
        .pb(theme::SM)
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(text.into())
        .into_any_element()
}

fn quiet(text: String, p: &Palette) -> AnyElement {
    div()
        .flex_none()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

fn skeleton() -> AnyElement {
    v_flex()
        .gap(theme::LG)
        .px(theme::MD)
        .pt(theme::SM)
        .children((0..5).map(|i| Skeleton::new().w(px(520. - 50. * (i % 3) as f32)).h(px(14.))))
        .into_any_element()
}

impl Render for StartView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let without = self.project.is_none();
        let no_model = self.blocked(cx).filter(|_| !without);
        let data = self.data.read(cx);
        let starting = data.starting;
        let targets = data.targets.value.clone();
        let error = data.targets.error.clone();
        let choices = match (self.kind, &targets, error) {
            _ if without && self.state.read(cx).projects.is_some() => {
                let chosen = self.state.read(cx).current_project();
                hint(nothing_to_review(chosen.map(|project| project.name.as_str())), &p)
            }
            (_, None, Some(error)) => hint(format!("Not available: {error}"), &p),
            (Kind::Worktree, _, _) => self.worktrees(&p, cx),
            (_, None, None) => skeleton(),
            (Kind::PullRequest, Some(targets), _) => self.pull_requests(targets, &p, cx),
            (Kind::Branches, Some(targets), _) => self.branches(targets, &p, cx),
            (Kind::Commits, Some(targets), _) => self.commits(targets, &p, cx),
        };
        let ready = !without && no_model.is_none() && !starting && self.target(cx).is_some();
        let selected = Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0);
        let start = Button::new("review-start")
            .label(if starting { "Starting…" } else { "Start review" })
            .primary()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(!ready)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
        let view = cx.entity();
        let tabs = parts::text_tabs(
            "review-kinds",
            Kind::ALL.map(|k| (k.label().into(), None)).into(),
            selected,
            &p,
            move |ix, _, cx| {
                view.update(cx, |this, cx| {
                    this.kind = Kind::ALL[ix];
                    cx.notify();
                })
            },
        );
        let header = parts::ReaderHeader {
            id: "review-start-header",
            lead: vec![
                icons::pull_request().size(px(15.)).flex_none().into_any_element(),
                div().flex_none().child("New review").into_any_element(),
            ],
            actions: Vec::new(),
            title: h_flex()
                .min_w_0()
                .gap(theme::MD)
                .child(
                    div()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Review a change in"),
                )
                .child(self.project_button(cx))
                .into_any_element(),
            meta: vec![tabs],
        }
        .build(&p)
        .pb_0();
        v_flex()
            .size_full()
            .bg(p.surface)
            .child(header)
            .child(
                div().flex_1().min_h_0().overflow_y_scrollbar().child(column(
                    v_flex()
                        .py(theme::LG)
                        .gap(theme::LG)
                        .children(no_model.map(|why| blocked("review-providers", why, &self.state, &p)))
                        .child(choices),
                )),
            )
            .child(composer::composer(
                &self.note,
                Some("Reads only. It never changes a file.".into()),
                vec![self.picker(&p, cx)],
                vec![start.into_any_element()],
                &p,
            ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::reviewer::TargetCommit;

    #[test]
    fn a_folder_without_a_repository_leaves_the_page_with_none() {
        let shop = Some(("shop".into(), Some("shop".into())));
        let notes = Some(("notes".into(), None));
        let first = || Some(SharedString::from("first"));
        // Another project is chosen in the sidebar: its repository, or none at all.
        assert_eq!(next(&None, &shop, false, first), Some(Some("shop".into())));
        assert_eq!(next(&shop, &notes, true, first), Some(None));
        assert_eq!(next(&notes, &shop, false, first), Some(Some("shop".into())));
        // The same one again: what was picked on the page stays.
        assert_eq!(next(&shop, &shop, true, first), None);
        assert_eq!(next(&notes, &notes, false, first), None);
        // All projects: the first one, unless there is one already.
        assert_eq!(next(&notes, &None, false, first), Some(Some("first".into())));
        assert_eq!(next(&shop, &None, true, first), None);
        assert!(nothing_to_review(Some("notes")).starts_with("notes has no git repository"));
        assert!(nothing_to_review(None).starts_with("No project has"));
    }

    fn targets() -> Targets {
        let commit = |sha: &str| TargetCommit {
            sha: sha.into(),
            ..Default::default()
        };
        Targets {
            default_branch: Some("main".into()),
            commits: vec![commit("c3"), commit("c2"), commit("c1")],
            ..Default::default()
        }
    }

    #[test]
    fn a_choice_becomes_a_target_once_it_is_complete() {
        let targets = targets();
        let mut choice = Choice::default();
        for kind in Kind::ALL {
            assert_eq!(choice.target(kind, &targets), None, "{kind:?}");
        }
        choice.head = Some("feat/x".into());
        assert_eq!(
            choice.target(Kind::Branches, &targets),
            Some(json!({ "kind": "branches", "base": "main", "head": "feat/x" }))
        );
        choice.base = Some("feat/x".into());
        assert_eq!(choice.target(Kind::Branches, &targets), None, "a branch against itself");
    }

    #[test]
    fn the_work_of_an_issue_is_chosen_for_its_review() {
        let targets = targets();
        // An open pull request: that one, in the list of pull requests.
        let (kind, choice) = Choice::of_issue(Some(12), Some("/w/shop-5"));
        assert_eq!(kind, Kind::PullRequest);
        assert_eq!(choice.target(kind, &targets), Some(Target::pr(12)));
        // No pull request: the worktree of the issue.
        let (kind, choice) = Choice::of_issue(None, Some("/w/shop-5"));
        assert_eq!(kind, Kind::Worktree);
        assert_eq!(choice.target(kind, &targets), Some(Target::worktree("/w/shop-5")));
        // Neither is known: the page as it starts, with nothing chosen.
        assert_eq!(Choice::of_issue(None, None), (Kind::default(), Choice::default()));
    }

    #[test]
    fn commits_are_one_or_everything_between_two() {
        let targets = targets();
        let mut choice = Choice::default();
        choice.pick_commit(2);
        assert_eq!(
            choice.target(Kind::Commits, &targets),
            Some(json!({ "kind": "commits", "base": "c1^", "head": "c1" }))
        );
        choice.pick_commit(0);
        assert_eq!(
            choice.target(Kind::Commits, &targets),
            Some(json!({ "kind": "commits", "base": "c1^", "head": "c3" }))
        );
        choice.pick_commit(1);
        assert_eq!(choice.range(), Some((1, 1)), "a third click starts over");
    }
}

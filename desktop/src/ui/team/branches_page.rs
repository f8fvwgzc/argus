//! Workspaces > Branches: the branches people and agents of the workspace change code on together
//! (`branches/list.rs`), and the page of the one that is open (`branches/one.rs`).
//!
//! ```text
//!  Branches                                                  [New branch]
//!  3 open, 4 closed
//!  ┌────────────────────────────────────────────────────────────────────┐
//!  │ #fix-login   web  api                               ● Fix needed   │
//!  │ Saraa's agent, Tomo · 5 files · web #12 draft              14:20   │
//!  └────────────────────────────────────────────────────────────────────┘
//!  > Closed  4
//!  > From members with Argus 0.8.0  2
//! ```
//!
//! A member with Argus 0.8.0 shares a branch as a whole: it is fetched and opened here in a
//! worktree of its own. What such a row says and offers ([`offer`]) is the same in the panel of
//! the chat. Every row keeps its height when a poll answers: a state changes its words and its
//! button, never where it is.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::branches::list::{self, Look};
use super::branches::one::BranchView;
use super::branches::words as branch_words;
use super::data::TeamData;
use super::dialogs::Ask;
use super::page;
use super::words::{self, Branch};
use crate::api::team::{Overlap, Shared, Workspace, unix_of};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::projects::style;
use crate::ui::widgets::{self, unix_now, wide_tip};
use crate::ui::{icons, parts};

/// Under this width of the page the rows leave the pull requests out.
const NARROW: f32 = 640.;

/// The branches of the workspace that is shown, or the one that is open.
pub struct BranchesPage {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    one: Entity<BranchView>,
    /// Which of the two folds under the list are open.
    closed: bool,
    old: bool,
    _subscriptions: Vec<Subscription>,
}

impl BranchesPage {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        let one = cx.new(|cx| BranchView::new(state.clone(), data.clone(), cx));
        Self {
            state,
            data,
            one,
            closed: false,
            old: false,
            _subscriptions: subscriptions,
        }
    }

    /// A group of rows that is folded away under its name.
    fn fold(
        &self,
        name: &'static str,
        rows: Vec<AnyElement>,
        open: bool,
        turn: fn(&mut Self),
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = parts::fold_head(name, name, rows.len().to_string(), open, p)
            .px(gpui::Pixels::ZERO)
            .on_click(cx.listener(move |this, _, _, cx| {
                turn(this);
                cx.notify();
            }));
        v_flex()
            .w_full()
            .flex_none()
            .child(head)
            .children(open.then(|| parts::card_rows(rows, p)))
            .into_any_element()
    }

    /// The page without a branch: what one is for.
    fn none_yet(&self, new: Option<AnyElement>, p: &Palette) -> AnyElement {
        div()
            .w_full()
            .h(px(220.))
            .child(page::sentence(NONE_YET, WHAT_FOR.into(), new, p))
            .into_any_element()
    }
}

impl Render for BranchesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if self.state.read(cx).place.open_branch().is_some() {
            return div().size_full().child(self.one.clone()).into_any_element();
        }
        let data = self.data.read(cx);
        let listening = data.listening();
        let Some(workspace) = data.shown_workspace(cx) else {
            return div().size_full().into_any_element();
        };
        let new = |id: &'static str| {
            let ask = Ask::NewBranch {
                workspace: workspace.id.clone(),
                name: None,
            };
            let button = parts::head_button(id)
                .icon(parts::head_icon(icons::git_branch()))
                .label("New branch")
                .on_click(page::asks(&self.data, ask));
            workspace.takes_part().then(|| button.into_any_element())
        };
        let look = Look {
            workspace: &workspace,
            state: &self.state,
            listening,
            wide: style::page_width(window, cx) >= NARROW,
            now: unix_now(),
        };
        let (open, closed): (Vec<_>, Vec<_>) = workspace.branches.iter().partition(|branch| branch.is_open());
        // A member that was removed gets nothing any more: what is left are the own folders.
        let mine = |branch: &&&crate::api::workspace::Branch| {
            !workspace.removed || !branch_words::own_folders(branch).is_empty()
        };
        let rows = |branches: &[&crate::api::workspace::Branch]| -> Vec<AnyElement> {
            branches
                .iter()
                .filter(mine)
                .map(|branch| list::row(&look, branch, &p))
                .collect()
        };
        let (open, closed) = (rows(&open), rows(&closed));
        let shared: Vec<AnyElement> = workspace
            .shared
            .iter()
            .filter(|shared| !workspace.removed || shared.worktree.is_some())
            .map(|shared| shared_row(&workspace, shared, &self.data, look.now, &p, cx))
            .collect();
        let overlaps = workspace.overlaps.iter().map(|o| overlap_row(&workspace, o, &p, cx));
        let overlaps: Vec<AnyElement> = overlaps.collect();
        let mut groups = match (open.is_empty(), workspace.removed) {
            (true, true) => Vec::new(),
            (true, false) => vec![self.none_yet(new("team-new-branch-first"), &p)],
            (false, _) => vec![page::group(None, open, "", &p)],
        };
        if !overlaps.is_empty() && !workspace.removed {
            groups.push(page::group(Some(OVERLAPS.into()), overlaps, "", &p));
        }
        if !closed.is_empty() {
            groups.push(self.fold("Closed", closed, self.closed, |this| this.closed = !this.closed, &p, cx));
        }
        if !shared.is_empty() {
            groups.push(self.fold(OLD, shared, self.old, |this| this.old = !this.old, &p, cx));
        }
        page::list_page(
            "team-branches",
            "Branches",
            match workspace.removed {
                true => branch_words::REMOVED.into(),
                false => branch_words::count(&workspace),
            },
            new("team-new-branch").into_iter().collect(),
            groups,
            &p,
        )
    }
}

/// What stands in the place of the rows while there is no branch.
pub const NONE_YET: &str = "No branch yet";
pub const WHAT_FOR: &str = "On a branch people and agents change code together. It can be in several repositories.";
/// The name of the group of the branches that a member shares the way 0.8.0 does.
pub const OLD: &str = "Shared with Argus 0.8.0";
/// The name of the group of the files two members change at once.
pub const OVERLAPS: &str = "Same file changed by two";
/// What stands in the place of its rows while there is none.
pub const NO_OVERLAP: &str = "No file is changed by two members at once.";

/// What the row of a shared branch says, and the button at its right.
pub struct Offer {
    /// Whose it is, how many files, how far it is.
    pub line: String,
    /// The fetch failed.
    pub failed: bool,
    /// A second line: why it failed, that there are newer commits, the worktree it is opened in.
    pub under: Option<Under>,
    pub button: Option<Button>,
}

/// The second line of an [`Offer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Under {
    Why(String),
    Note(&'static str),
    Worktree(String),
}

/// A small button of a row.
fn act(id: String, label: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .label(label)
        .dense()
        .rounded(theme::RADIUS_BUTTON)
}

/// What can be done with a shared branch, in words and as a button.
pub fn offer(workspace: &Workspace, shared: &Shared, data: &Entity<TeamData>, cx: &App) -> Offer {
    let state = words::branch_state(shared);
    let busy = data.read(cx).is_busy(&shared.id);
    let may = workspace.takes_part();
    let call = |run: fn(&mut TeamData, &str, &str, &mut Context<TeamData>)| {
        let (data, workspace, id) = (data.clone(), workspace.id.clone(), shared.id.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            data.update(cx, |data, cx| run(data, &workspace, &id, cx));
        }
    };
    let whose = match shared.mine {
        true => "You".to_string(),
        false => shared.member_name.clone(),
    };
    let facts = format!("{whose} · {}", words::files(shared.files));
    let (line, button): (String, Option<Button>) = match &state {
        Branch::Mine => (
            facts,
            Some(
                act(format!("team-unshare-{}", shared.id), "Stop sharing")
                    .ghost()
                    .loading(busy)
                    .on_click(call(TeamData::unshare)),
            ),
        ),
        // Newer commits than those that are here: the same button, and why under it.
        Branch::Offered | Branch::Newer => (
            facts,
            may.then(|| {
                act(format!("team-fetch-{}", shared.id), "Fetch")
                    .loading(busy)
                    .on_click(call(TeamData::fetch))
            }),
        ),
        Branch::Fetching(bytes) => (
            format!("Fetching · {}", widgets::size(*bytes)),
            Some(
                act(format!("team-fetching-{}", shared.id), "Fetch")
                    .loading(true)
                    .disabled(true),
            ),
        ),
        Branch::Failed(_) => (
            "The fetch failed".into(),
            may.then(|| {
                act(format!("team-again-{}", shared.id), "Try again")
                    .loading(busy)
                    .on_click(call(TeamData::fetch))
            }),
        ),
        Branch::Fetched => (
            format!("{facts} · fetched"),
            may.then(|| {
                // It asks first: the worktree holds a teammate's code.
                let ask = Ask::OpenWorktree {
                    workspace: workspace.id.clone(),
                    shared: shared.id.clone(),
                    branch: shared.branch.clone(),
                };
                act(format!("team-open-{}", shared.id), "Open in a worktree")
                    .loading(busy)
                    .on_click(page::asks(data, ask))
            }),
        ),
        // Fetched again by this app after it was opened: the worktree is moved by a click.
        Branch::Opened(_) => (
            format!("{facts} · opened"),
            (may && words::update_offered(shared, data.read(cx).is_behind(&shared.id))).then(|| {
                act(format!("team-update-{}", shared.id), words::UPDATE)
                    .loading(busy)
                    .on_click(call(TeamData::forward))
            }),
        ),
    };
    let failed = matches!(state, Branch::Failed(_));
    let under = match state {
        Branch::Failed(why) => Some(Under::Why(why)),
        Branch::Newer => Some(Under::Note(words::NEWER)),
        Branch::Opened(worktree) => Some(Under::Worktree(worktree)),
        _ => None,
    };
    Offer {
        line,
        failed,
        under,
        button,
    }
}

/// The second line of a row; `why` a fetch failed is told in full, the others on one line.
pub fn under_line(under: &Under, p: &Palette) -> AnyElement {
    match under {
        Under::Why(why) => div()
            .w_full()
            .min_w_0()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(why.clone())
            .into_any_element(),
        Under::Note(note) => quiet(*note, p).into_any_element(),
        Under::Worktree(worktree) => h_flex()
            .w_full()
            .min_w_0()
            .gap(theme::XS)
            .text_color(p.dim)
            .child(icons::dense::worktree().size(px(11.)).flex_none())
            .child(quiet(worktree.clone(), p))
            .into_any_element(),
    }
}

/// A quiet second line of a row.
pub fn quiet(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text.into())
}

/// Who else changes a file: "Also changed by Bat on fix/price-rounding".
pub fn changed_by(workspace: &Workspace, overlap: &Overlap) -> String {
    let who: Vec<String> = overlap
        .members
        .iter()
        .map(|member| match branch_words::branch_there(workspace, &member.branch) {
            branch if branch.is_empty() => member.name.clone(),
            branch => format!("{} on {branch}", member.name),
        })
        .collect();
    match who.is_empty() {
        true => "A teammate changed it too".to_string(),
        false => format!("Also changed by {}", who.join(", ")),
    }
}

/// The name of a branch or a file, in the font of code, whole in its tooltip.
fn name(id: String, text: &str, cx: &App, p: &Palette) -> AnyElement {
    let text: SharedString = text.to_string().into();
    div()
        .id(SharedString::from(id))
        .flex_1()
        .min_w_0()
        .truncate()
        .font_family(theme::mono(cx))
        .text_size(theme::MONO)
        .text_color(p.ink)
        .child(text.clone())
        .tooltip(wide_tip(text))
        .into_any_element()
}

fn shared_row(
    workspace: &Workspace,
    shared: &Shared,
    data: &Entity<TeamData>,
    now: i64,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    let offer = offer(workspace, shared, data, cx);
    let line = match unix_of(&shared.shared_at).filter(|_| !offer.failed) {
        Some(at) => format!("{} · shared {}", offer.line, widgets::when_short(at, now)),
        None => offer.line,
    };
    // Under the name, not under the icon.
    let inset = px(14.) + theme::SM;
    let left = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(2.))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(theme::SM)
                .child(icons::git_branch().size(px(14.)).flex_none().text_color(p.dim))
                .child(name(format!("team-branch-{}", shared.id), &shared.branch, cx, p)),
        )
        .child(
            div()
                .w_full()
                .pl(inset)
                .child(quiet(line, p).text_color(if offer.failed { p.bad } else { p.dim })),
        )
        .children(
            offer
                .under
                .as_ref()
                .map(|under| div().w_full().pl(inset).child(under_line(under, p))),
        );
    page::list_line(left, offer.button.map(IntoElement::into_any_element)).into_any_element()
}

fn overlap_row(workspace: &Workspace, overlap: &Overlap, p: &Palette, cx: &App) -> AnyElement {
    let repo = overlap.repo.as_deref().map(|repo| workspace.repo_name(repo));
    let facts = match repo.filter(|_| workspace.repos.len() > 1) {
        Some(repo) => format!("{repo} · {}", changed_by(workspace, overlap)),
        None => changed_by(workspace, overlap),
    };
    let left = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(2.))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(theme::SM)
                .child(icons::alert().size(px(14.)).flex_none().text_color(p.warn))
                .child(name(format!("team-overlap-{}", overlap.path), &overlap.path, cx, p)),
        )
        .child(div().w_full().pl(px(14.) + theme::SM).child(quiet(facts, p)));
    page::list_line(left, None).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::OverlapMember;

    #[test]
    fn a_file_of_two_names_who_changes_it_and_where() {
        let member = |name: &str, branch: &str| OverlapMember {
            name: name.into(),
            branch: branch.into(),
            ..Default::default()
        };
        let overlap = |members: Vec<OverlapMember>| Overlap {
            members,
            ..Default::default()
        };
        let workspace = Workspace {
            branches: vec![crate::api::workspace::Branch {
                name: "prices".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let said = |members: Vec<OverlapMember>| changed_by(&workspace, &overlap(members));
        assert_eq!(
            said(vec![member("Bat", "fix/price"), member("Tomo", " ")]),
            "Also changed by Bat on fix/price, Tomo"
        );
        assert_eq!(
            said(vec![member("Saraa", "argus/prices")]),
            "Also changed by Saraa on #prices"
        );
        assert_eq!(said(Vec::new()), "A teammate changed it too");
    }
}

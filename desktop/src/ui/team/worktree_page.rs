//! Workspaces > People > a worktree: what a member changes right now in a folder that is no copy
//! of a branch of the workspace, while that member shows it.
//!
//! ```text
//!  ‹  Saraa's changes in web   feat/cart-totals                      3 s ago
//!  src/cart.ts        +4 −1 │ 12    const sum = lines.reduce(…)
//!  src/total.ts       +2    │ 13 +  return round(sum)
//! ```
//!
//! "Show my open changes to members" in the menu of a workspace switches it on, and off again.
//! From then on nothing of it stands here, also not what was read before. The files are asked for
//! by [`ChangesView`], as those of a branch are, and only while the page is on the screen.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_component::button::Button;
use gpui_component::{h_flex, v_flex};

use super::agent_words::person;
use super::branches::one::fresh;
use super::branches::words as branch_words;
use super::changes::{ChangesView, Said, Target};
use super::data::TeamData;
use super::page;
use crate::api::team::{self, Member, MemberWorktree, Workspace};
use crate::api::workspace::{Of, Where};
use crate::state::{AppState, WorkspacePart, WorktreeOf};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::projects::style;
use crate::ui::widgets::{unix_now, wide_tip};
use crate::ui::{icons, parts};

/// Whether the changes in a worktree can be looked at from here: its owner shows them, and both
/// take part. Whether that computer is online now is asked when it is looked at.
pub fn shows_changes(workspace: &Workspace, member: &Member, worktree: &MemberWorktree) -> bool {
    let repo = worktree.repo.as_deref().and_then(|id| workspace.repo(id));
    let shown = worktree.open && repo.is_some() && !member.me && !member.left;
    shown && member.role != team::VIEWER && workspace.takes_part()
}

/// The worktree that is open, while its changes can be looked at.
fn found<'a>(workspace: &'a Workspace, open: &WorktreeOf) -> Option<(&'a Member, &'a MemberWorktree)> {
    let member = workspace.member(&open.member)?;
    let is =
        |worktree: &&MemberWorktree| worktree.name == open.name && worktree.repo.as_deref() == Some(open.repo.as_str());
    let worktree = member.worktrees.iter().find(is)?;
    shows_changes(workspace, member, worktree).then_some((member, worktree))
}

/// "Saraa's changes in web".
fn title(workspace: &Workspace, open: &WorktreeOf) -> String {
    let name = workspace.member(&open.member).map_or("", |member| &member.name);
    format!("{}'s changes in {}", person(name), workspace.repo_name(&open.repo))
}

/// Its branch, and its folder where that has another name than the repository.
fn facts(workspace: &Workspace, worktree: &MemberWorktree) -> String {
    let branch = match worktree.branch.trim() {
        "" => "no branch",
        branch => branch,
    };
    let repo = worktree.repo.as_deref().map_or("", |repo| workspace.repo_name(repo));
    match worktree.name.trim() {
        folder if folder.is_empty() || folder == repo => branch.to_string(),
        folder => format!("{branch} · {folder}"),
    }
}

/// What is said while nothing is changed there: a title and a sentence. The row of the folder
/// counts new files too, and their lines are not shown.
fn nothing(member: &Member) -> (String, String) {
    let name = person(&member.name);
    let text = format!("What {name} changes in this folder shows here, new files once git tracks them.");
    ("No changes now".into(), text)
}

/// Under the files: the row of the folder counts one that is not among them.
const NOT_LISTED: &str = "New files show here once git tracks them.";

/// What stands in the place of the changes when they may not be seen, or cannot be, any more.
fn hidden(workspace: &Workspace, open: &WorktreeOf) -> (&'static str, String) {
    let name = workspace.member(&open.member).map_or("", |member| &member.name);
    let why = match workspace.takes_part() {
        true => format!("{} does not show them any more, or the folder is gone.", person(name)),
        // It is about this computer, and not about what the owner of the folder did.
        false if workspace.removed => branch_words::REMOVED.into(),
        false => branch_words::VIEWER.into(),
    };
    ("These changes are not here any more", why)
}

/// The changes in the worktree that is open.
pub struct WorktreeView {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    changes: Entity<ChangesView>,
    _subscriptions: Vec<Subscription>,
}

impl WorktreeView {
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
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Asks for the changes of the worktree that is the place. One that is not shown any more is
    /// forgotten.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.state.read(cx).place.open_worktree().cloned() else {
            return;
        };
        let Some(workspace) = self.data.read(cx).shown_workspace(cx) else {
            return;
        };
        match found(&workspace, &open) {
            Some((member, _)) => {
                let of = Of::Member(open.member.clone());
                let said = Said {
                    nothing: nothing(member),
                    asking: branch_words::asking(&workspace, &of),
                    away: None,
                };
                let repos = [(open.repo.clone(), workspace.repo_name(&open.repo).to_string())];
                let target = Target {
                    workspace: workspace.id.clone(),
                    at: Where::Worktree(open.name),
                    of,
                };
                self.changes
                    .update(cx, |changes, cx| changes.show(target, &repos, said, cx));
            }
            None => self.changes.update(cx, |changes, cx| changes.leave(cx)),
        }
        cx.notify();
    }

    fn head(&self, title: String, facts: String, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.clone();
        let back = parts::icon_button("worktree-back", icons::chevron_left(), "People").on_click(move |_, _, cx| {
            state.update(cx, |state, cx| state.select_workspace_part(WorkspacePart::People, cx))
        });
        let at = self.changes.read(cx).known().at().map(|at| fresh(at, unix_now()));
        let facts = SharedString::from(facts);
        h_flex()
            .w_full()
            .flex_none()
            .px(parts::PAGE_INSET)
            .pt(theme::MD)
            .pb(theme::SM)
            .gap(theme::XS)
            .child(back.flex_none())
            .child(
                h_flex()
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
                            .child(title),
                    )
                    .child(
                        div()
                            .id("worktree-facts")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(facts.clone())
                            .tooltip(wide_tip(facts)),
                    ),
            )
            .children(at.map(|at| {
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(at)
            }))
            .into_any_element()
    }
}

impl Render for WorktreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let open = self.state.read(cx).place.open_worktree().cloned();
        let (Some(open), Some(workspace)) = (open, self.data.read(cx).shown_workspace(cx)) else {
            return div().size_full().into_any_element();
        };
        let Some((_, worktree)) = found(&workspace, &open) else {
            let (title, why) = hidden(&workspace, &open);
            let state = self.state.clone();
            let people = Button::new("worktree-people")
                .label("People")
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| state.select_workspace_part(WorkspacePart::People, cx))
                });
            return page::sentence(title, why.into(), Some(people.into_any_element()), &p);
        };
        let head = self.head(title(&workspace, &open), facts(&workspace, worktree), &p, cx);
        let width = style::page_width(window, cx);
        self.changes.update(cx, |changes, cx| changes.set_width(width, cx));
        let lacks = self.changes.read(cx).known().lacks_one_of(&worktree.changed_files);
        let note = lacks.then(|| {
            div()
                .w_full()
                .flex_none()
                .px(parts::PAGE_INSET)
                .pb(theme::SM)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(NOT_LISTED)
        });
        v_flex()
            .size_full()
            .child(head)
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .px(parts::PAGE_INSET)
                    .pb(theme::SM)
                    .child(self.changes.clone()),
            )
            .children(note)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The workspace of Bat: Saraa shows the changes in her folder web-2 of the repository web.
    fn shop(role: &str, saraa: serde_json::Value, worktree: serde_json::Value) -> Workspace {
        let mut member = json!({ "id": "saraa", "name": "Saraa", "role": "participant", "state": "online" });
        let mut tree = json!({ "name": "web-2", "branch": "feat/cart", "repo": "r_web", "open": true });
        for (at, more) in [(&mut member, saraa), (&mut tree, worktree)] {
            for (key, value) in more.as_object().into_iter().flatten() {
                at[key] = value.clone();
            }
        }
        member["worktrees"] = json!([tree]);
        serde_json::from_value(json!({
            "id": "w_1", "role": role, "me": "bat", "repos": [{ "id": "r_web", "name": "web" }], "members": [member],
        }))
        .unwrap()
    }

    fn open() -> WorktreeOf {
        WorktreeOf {
            member: "saraa".into(),
            repo: "r_web".into(),
            name: "web-2".into(),
        }
    }

    #[test]
    fn only_what_a_member_shows_can_be_looked_at_and_only_by_who_takes_part() {
        let seen = |role: &str, saraa, worktree| found(&shop(role, saraa, worktree), &open()).is_some();
        let same = || json!({});
        assert!(seen("participant", same(), same()));
        assert!(seen("admin", same(), same()));
        // Not switched on, or off again: nothing that was read before stays on the page.
        assert!(!seen("participant", same(), json!({ "open": false })));
        // A viewer sees names and numbers, and shows nothing more.
        assert!(!seen("viewer", same(), same()));
        assert!(!seen("participant", json!({ "role": "viewer" }), same()));
        // Who left shows nothing, and the own folder is looked at in Repository.
        assert!(!seen("participant", json!({ "left": true }), same()));
        assert!(!seen("participant", json!({ "me": true }), same()));
        // A repository that is in no list here, another folder.
        assert!(!seen("participant", same(), json!({ "repo": null })));
        assert!(!seen("participant", same(), json!({ "repo": "r_gone" })));
        assert!(!seen("participant", same(), json!({ "name": "web" })));
        // A computer that is away can come back: the page stays and says so.
        assert!(seen("participant", json!({ "state": "away" }), same()));
    }

    #[test]
    fn the_page_says_whose_changes_they_are_and_where() {
        let shop = shop("participant", json!({}), json!({}));
        let tree = |name: &str, branch: &str| MemberWorktree {
            name: name.into(),
            branch: branch.into(),
            repo: Some("r_web".into()),
            ..Default::default()
        };
        assert_eq!(title(&shop, &open()), "Saraa's changes in web");
        assert_eq!(facts(&shop, &tree("web-2", "feat/cart")), "feat/cart · web-2");
        assert_eq!(facts(&shop, &tree("web", "feat/cart")), "feat/cart");
        assert_eq!(facts(&shop, &tree("web", " ")), "no branch");
        let (title, text) = nothing(shop.member("saraa").unwrap());
        assert_eq!(title, "No changes now");
        assert_eq!(
            text,
            "What Saraa changes in this folder shows here, new files once git tracks them."
        );
        let (title, why) = hidden(&shop, &open());
        assert_eq!(title, "These changes are not here any more");
        assert_eq!(why, "Saraa does not show them any more, or the folder is gone.");
    }

    #[test]
    fn who_may_not_look_any_more_reads_that_it_is_about_this_computer() {
        let mut shop = shop("viewer", json!({}), json!({}));
        let why = |shop: &Workspace| hidden(shop, &open()).1;
        assert_eq!(why(&shop), "A viewer sees names and numbers, not code.");
        shop.removed = true;
        assert!(why(&shop).starts_with("You are not in this workspace any more."));
    }
}

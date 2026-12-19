//! Where the work of an issue is: its branch and its worktree, and the way to start over in new
//! ones. Without it an issue whose folder was removed could not be worked on again.

use gpui::{
    AnyElement, App, ClipboardItem, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{Sizable as _, h_flex};
use serde_json::{Value, json};

use super::BoardData;
use crate::api::board::Issue;
use crate::theme::{self, Palette};
use crate::ui::projects::style;
use crate::ui::{icons, parts};

/// What an issue lets go of, so that its next work gets a new one. Nothing is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fresh {
    Worktree,
    WorktreeAndBranch,
}

impl Fresh {
    fn patch(self) -> Value {
        match self {
            Self::Worktree => json!({ "worktree": null }),
            Self::WorktreeAndBranch => json!({ "worktree": null, "branch": "" }),
        }
    }

    fn show(self, issue: &mut Issue) {
        issue.worktree = None;
        if self == Self::WorktreeAndBranch {
            issue.branch = None;
        }
    }
}

type Offer = (Fresh, &'static str, &'static str);

/// What can be let go of, with its name and what happens then. Nothing during a run, which goes on
/// in the folder it began in.
fn offers(issue: &Issue) -> Vec<Offer> {
    let has = |text: &Option<String>| text.as_ref().is_some_and(|t| !t.is_empty());
    match (has(&issue.worktree), has(&issue.branch)) {
        _ if issue.is_running() => Vec::new(),
        (true, true) => vec![
            (
                Fresh::Worktree,
                "Use a new worktree",
                "The next work starts from this branch in a new folder. The old folder is not deleted.",
            ),
            (
                Fresh::WorktreeAndBranch,
                "Use a new worktree and branch",
                "The next work starts from the default branch. The old folder and branch are not deleted.",
            ),
        ],
        (true, false) => vec![(
            Fresh::Worktree,
            "Use a new worktree",
            "The next work starts from the default branch in a new folder. The old folder is not deleted.",
        )],
        (false, true) => vec![(
            Fresh::WorktreeAndBranch,
            "Use a new branch",
            "The next work starts from the default branch. The old branch is not deleted.",
        )],
        (false, false) => Vec::new(),
    }
}

/// The values of the facts "Branch" and "Worktree". What can be let go of is in the menu of the
/// worktree, or in that of the branch once there is no worktree.
pub(super) fn facts(issue: &Issue, data: &Entity<BoardData>, p: &Palette, cx: &App) -> (AnyElement, AnyElement) {
    let path = |text: String| {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_family(theme::mono(cx))
            .text_size(theme::LABEL)
            .child(text)
    };
    let offers = offers(issue);
    let some = |text: &Option<String>| text.clone().filter(|t| !t.is_empty());
    let worktree = some(&issue.worktree);
    let branch = match some(&issue.branch) {
        None => quiet("Made when work starts", p),
        Some(name) => {
            let own = (worktree.is_none() && !offers.is_empty()).then(|| {
                let fresh = with_offers(&offers, issue, data, p);
                more("issue-branch").dropdown_menu(move |menu, _, _| fresh(menu))
            });
            h_flex()
                .gap(theme::XS)
                .child(path(name))
                .children(own)
                .into_any_element()
        }
    };
    let Some(folder) = worktree else {
        return (branch, quiet("None yet", p));
    };
    let shown = path(style::tilde(&folder));
    let fresh = with_offers(&offers, issue, data, p);
    let menu = more("issue-worktree").dropdown_menu(move |menu, _, _| {
        let (copied, opened) = (folder.clone(), folder.clone());
        let menu = menu
            .item(
                PopupMenuItem::new("Show in Finder")
                    .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&opened))),
            )
            .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            }));
        fresh(if offers.is_empty() { menu } else { menu.separator() })
    });
    let worktree = h_flex().gap(theme::XS).child(shown).child(menu).into_any_element();
    (branch, worktree)
}

/// The "…" of a fact.
fn more(id: &'static str) -> Button {
    Button::new(id)
        .icon(icons::more().size(px(14.)))
        .ghost()
        .small()
        .rounded(theme::RADIUS_BUTTON)
}

/// Adds the offers to a menu.
fn with_offers(
    offers: &[Offer],
    issue: &Issue,
    data: &Entity<BoardData>,
    p: &Palette,
) -> impl Fn(PopupMenu) -> PopupMenu + 'static {
    let (offers, id, data, p) = (offers.to_vec(), issue.id.clone(), data.clone(), *p);
    move |menu| {
        offers.iter().fold(menu, |menu, (fresh, name, hint)| {
            let (fresh, id, data) = (*fresh, id.clone(), data.clone());
            let lines = [SharedString::from(*hint)];
            menu.item(parts::menu_item(*name, &lines, &p).on_click(move |_, _, cx| {
                data.update(cx, |data, cx| {
                    data.edit_issue(&id, fresh.patch(), |issue| fresh.show(issue), cx);
                });
            }))
        })
    }
}

pub(super) fn quiet(text: &'static str, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(worktree: &str, branch: &str) -> Issue {
        Issue {
            worktree: Some(worktree.into()),
            branch: Some(branch.into()),
            ..Default::default()
        }
    }

    fn names(issue: &Issue) -> Vec<&'static str> {
        offers(issue).into_iter().map(|(_, name, _)| name).collect()
    }

    #[test]
    fn a_worktree_and_then_its_branch_can_be_let_go_of() {
        let mut issue = issue("/w/7-fix", "argus/7-fix");
        assert_eq!(names(&issue), ["Use a new worktree", "Use a new worktree and branch"]);
        let (first, ..) = offers(&issue)[0];
        assert_eq!(first.patch(), json!({ "worktree": null }));
        first.show(&mut issue);
        assert_eq!(
            (issue.worktree.as_deref(), issue.branch.as_deref()),
            (None, Some("argus/7-fix"))
        );

        // The branch may be gone as well.
        assert_eq!(names(&issue), ["Use a new branch"]);
        let (last, ..) = offers(&issue)[0];
        assert_eq!(last.patch(), json!({ "worktree": null, "branch": "" }));
        last.show(&mut issue);
        assert_eq!(issue.branch, None);
        assert!(names(&issue).is_empty());
    }

    #[test]
    fn every_offer_says_that_nothing_is_deleted() {
        for issue in [issue("/w", "b"), issue("/w", ""), issue("", "b")] {
            assert!(!offers(&issue).is_empty());
            for (_, name, hint) in offers(&issue) {
                assert!(hint.ends_with("not deleted."), "{name}: {hint}");
            }
        }
    }

    #[test]
    fn nothing_is_let_go_of_during_a_run() {
        let mut issue = issue("/w/7-fix", "argus/7-fix");
        issue.run.state = "running".into();
        assert!(names(&issue).is_empty());
    }
}

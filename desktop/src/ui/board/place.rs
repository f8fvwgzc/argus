//! Where the work of an issue is: its branch and its worktree, and the way to start over in new
//! ones. Without it an issue whose folder was removed could not be worked on again.

use gpui::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{Sizable as _, h_flex};
use serde_json::{Value, json};

use super::issue::IssueView;
use super::{BoardData, ground};
use crate::api::board::{Issue, WorkPlace};
use crate::theme::{self, Palette};
use crate::ui::projects::style;
use crate::ui::widgets::wide_tip;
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

/// What the row "Branch" says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BranchShown {
    /// The branch the issue holds.
    Own(String),
    /// The issue holds none: the branch its worktree is on, as the project's list of worktrees
    /// has it.
    OfWorktree(String),
    /// The issue has a worktree and no branch is known for it.
    Unknown,
    /// Work has not started: the branch is made then.
    Later,
}

/// `of_worktree`: the branch of the issue's worktree in the project's list of worktrees, when
/// the app has that list and the worktree is on a branch.
fn branch_shown(issue: &Issue, of_worktree: Option<String>) -> BranchShown {
    let own = issue.branch.clone().filter(|name| !name.is_empty());
    match (own, issue.has_worktree()) {
        (Some(name), _) => BranchShown::Own(name),
        (None, false) => BranchShown::Later,
        (None, true) => of_worktree
            .filter(|name| !name.is_empty())
            .map_or(BranchShown::Unknown, BranchShown::OfWorktree),
    }
}

/// The values of the facts of an issue that say where its work is.
pub(super) struct Facts {
    /// The repository the work will be done in, while there is no worktree and when the engine
    /// can say it.
    pub repository: Option<AnyElement>,
    pub branch: AnyElement,
    pub worktree: AnyElement,
}

/// A name in the font of code and a quiet word about it, under it where there is no room.
fn named(says: ground::Says, p: &Palette, cx: &App) -> gpui::Div {
    let name = (!says.name.is_empty()).then(|| {
        div()
            .max_w_full()
            .truncate()
            .font_family(theme::mono(cx))
            .text_size(theme::LABEL)
            .child(says.name)
    });
    let more = (!says.more.is_empty()).then(|| {
        let more = div().text_size(theme::CAPTION).text_color(p.dim);
        more.child(says.more)
    });
    h_flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .gap_x(theme::SM)
        .children(name)
        .children(more)
}

/// The value of the fact "Repository", with what can be done with it.
fn repository(place: &WorkPlace, view: &Entity<IssueView>, p: &Palette, cx: &App) -> AnyElement {
    let row = named(ground::repository_row(place), p, cx);
    let menu = ground::folder(place).map(|folder| {
        let (folder, view) = (folder.to_string(), view.clone());
        let hint = [SharedString::from(match ground::for_all(place) {
            true => "All issues of this project go to the folder you choose.",
            false => "If the folder is not in this project, the issue goes to the project of that folder.",
        })];
        let p = *p;
        more("issue-repository").dropdown_menu(move |menu, _, _| {
            let view = view.clone();
            folder_items(menu, &folder).separator().item(
                parts::menu_item("Use another repository…", &hint, &p)
                    .on_click(move |_, _, cx| view.update(cx, |this, cx| this.choose_place(cx))),
            )
        })
    });
    h_flex().gap(theme::XS).child(row).children(menu).into_any_element()
}

/// What can be done with every folder.
fn folder_items(menu: PopupMenu, folder: &str) -> PopupMenu {
    let (opened, copied) = (folder.to_string(), folder.to_string());
    menu.item(
        PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&opened))),
    )
    .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    }))
}

/// The facts of an issue that say where its work is. What can be let go of is in the menu of the
/// worktree, or in that of the branch once there is no worktree. `of_worktree`: see
/// [`branch_shown`].
pub(super) fn facts(
    issue: &Issue,
    of_worktree: Option<String>,
    view: &Entity<IssueView>,
    data: &Entity<BoardData>,
    p: &Palette,
    cx: &App,
) -> Facts {
    let place = data.read(cx).work_place(issue);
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
    let branch = match branch_shown(issue, of_worktree) {
        BranchShown::Later => match place {
            Some(place) => named(ground::branch_row(place), p, cx).into_any_element(),
            None => quiet("Made when work starts", p),
        },
        BranchShown::Unknown => quiet("None", p),
        BranchShown::OfWorktree(name) => h_flex().child(path(name)).into_any_element(),
        BranchShown::Own(name) => {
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
        return Facts {
            repository: place.map(|place| repository(place, view, p, cx)),
            branch,
            worktree: quiet("None yet", p),
        };
    };
    // Worktrees of one project differ at the end of their paths: the start is what is cut.
    let shown = div()
        .id("issue-worktree-path")
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .font_family(theme::mono(cx))
        .text_size(theme::LABEL)
        .tooltip(wide_tip(folder.clone()))
        .child(style::tilde(&folder));
    let fresh = with_offers(&offers, issue, data, p);
    let menu = more("issue-worktree").dropdown_menu(move |menu, _, _| {
        let menu = folder_items(menu, &folder);
        fresh(if offers.is_empty() { menu } else { menu.separator() })
    });
    Facts {
        repository: None,
        branch,
        worktree: h_flex().gap(theme::XS).child(shown).child(menu).into_any_element(),
    }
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
    fn the_branch_row_says_what_is_true_of_the_issue() {
        let known = || Some("fix/charge".to_string());
        // Its own branch, whatever the list of worktrees says.
        assert_eq!(
            branch_shown(&issue("/w/7-fix", "argus/7-fix"), known()),
            BranchShown::Own("argus/7-fix".into())
        );
        assert_eq!(
            branch_shown(&issue("", "argus/7-fix"), None),
            BranchShown::Own("argus/7-fix".into())
        );
        // A worktree and no branch of its own: the branch the worktree is on, when it is known.
        assert_eq!(
            branch_shown(&issue("/w/7-fix", ""), known()),
            BranchShown::OfWorktree("fix/charge".into())
        );
        assert_eq!(branch_shown(&issue("/w/7-fix", ""), None), BranchShown::Unknown);
        assert_eq!(
            branch_shown(&issue("/w/7-fix", ""), Some(String::new())),
            BranchShown::Unknown
        );
        // Only an issue whose work has not started gets its branch later.
        assert_eq!(branch_shown(&issue("", ""), None), BranchShown::Later);
        assert_eq!(branch_shown(&Issue::default(), known()), BranchShown::Later);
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

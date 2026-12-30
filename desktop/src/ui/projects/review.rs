//! Repository > Changes (the tab "Review" until 0.5.5): the work in one worktree before its pull request.
//!
//! - Worktree picker (chips); "Show its changes" in the Worktrees view preselects one, and a chat the
//!   one that its folder is in. A folder that is in none shows no changes: they would be others.
//! - Banner: branch, base (merge-base with the default branch), N commits, M uncommitted,
//!   "X of Y viewed" with a progress bar, and what can be done with the work (`git.rs`).
//! - The files and the diff of the chosen one: a [`DiffPane`], fed from here. Its Viewed marks are kept
//!   by project and worktree.
//!
//! Spec: DESIGN.md §2 and §4 (`review`, `review/diff`), `.notes/research_adar.md` §3 and §5.

use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, relative,
};
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, h_flex, v_flex};

use super::data::{ProjectData, Remote, load};
use super::diff_pane::{DiffEvent, DiffPane, is_viewed};
use super::git::GitView;
use super::style::{self, icons, sp};
use crate::api::projects::{FileDiff, Review, Worktree, diff_path, review_path};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::widgets;

/// Three lines of worktrees, and a part of the fourth to say that there are more.
const PICKER: Pixels = px(116.);

/// The viewed-marks key of a worktree of a project.
pub fn viewed_scope(project: &str, worktree: &str) -> String {
    format!("{project}\u{1f}{worktree}")
}

/// The worktree shown when nothing picked one: the first with changes, else the main folder.
fn default_worktree(worktrees: &[Worktree]) -> Option<String> {
    worktrees
        .iter()
        .filter(|w| !w.missing)
        .find(|w| w.dirty > 0 || w.ahead_default > 0)
        .or_else(|| worktrees.iter().find(|w| !w.missing && w.kind == "main"))
        .or_else(|| worktrees.iter().find(|w| !w.missing))
        .map(|w| w.path.clone())
}

/// The worktree that `folder` is in: the deepest one, since a worktree can lie in another. `None` when
/// it is in none of them, or when that one is gone from the disk.
fn worktree_of<'a>(worktrees: &'a [Worktree], folder: &str) -> Option<&'a Worktree> {
    // Codex keeps the folder as it was typed, and git the real path: `/tmp` is a link on a Mac.
    let real = |path: &str| Path::new(path).canonicalize().unwrap_or_else(|_| PathBuf::from(path));
    let itself = worktrees.iter().find(|w| w.path == folder);
    let found = itself.or_else(|| {
        let folder = real(folder);
        let paths = worktrees.iter().map(|w| (w, real(&w.path)));
        let around = paths.filter(|(_, path)| folder.starts_with(path));
        around
            .max_by_key(|(_, path)| path.components().count())
            .map(|(worktree, _)| worktree)
    });
    found.filter(|w| !w.missing)
}

/// The Changes view (`RepoTab::Changes`): what changed in a worktree. The Reviewer's reviews are `ui/reviewer`.
pub struct ReviewView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    project: Option<SharedString>,
    worktree: Option<String>,
    /// (head, dirty, ahead) of the shown worktree when its review was asked for.
    worktree_sig: Option<(String, i64, i64)>,
    review: Remote<Review>,
    diff: Remote<FileDiff>,
    /// The file that `diff` is of.
    file: Option<String>,
    /// Commit, Push and Create pull request, for the same worktree.
    git: Entity<GitView>,
    /// The files and the diff, under the picker and the banner.
    pane: Entity<DiffPane>,
    logged_review: bool,
    logged_diff: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReviewView {
    /// With the project view's shared data.
    pub fn new(state: Entity<AppState>, data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        let git = cx.new(|cx| GitView::new(state.clone(), data.clone(), cx));
        let pane = cx.new(|cx| DiffPane::new(state.clone(), cx));
        let view = cx.entity().downgrade();
        let drawn_by = |part: fn(&mut Self, &mut Context<Self>) -> AnyElement| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let drawn = view.update(cx, part);
                drawn.unwrap_or_else(|_| div().into_any_element())
            }
        };
        pane.update(cx, |pane, _| {
            pane.set_header(drawn_by(Self::header));
            pane.set_waiting(drawn_by(Self::waiting));
        });
        let subscriptions = vec![
            cx.observe(&data, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe(&pane, |this, _, event, cx| {
                let DiffEvent::Wanted(file) = event;
                this.load_diff(file.clone(), cx);
            }),
        ];
        let mut view = Self {
            state,
            data,
            project: None,
            worktree: None,
            worktree_sig: None,
            review: Remote::default(),
            diff: Remote::default(),
            file: None,
            git,
            pane,
            logged_review: false,
            logged_diff: false,
            _subscriptions: subscriptions,
        };
        view.sync(cx);
        view
    }

    /// Follows the project, the picked worktree and the worktree's state.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (project, wanted, worktrees) = {
            let data = self.data.read(cx);
            (
                data.project_id.clone(),
                data.review_worktree.clone(),
                data.detail.value.as_ref().map(|d| d.worktrees.clone()),
            )
        };
        if project != self.project {
            self.project = project;
            self.worktree = None;
            self.worktree_sig = None;
            self.clear(cx);
            self.git.update(cx, |git, cx| git.show(None, None, cx));
        }
        let Some(worktrees) = worktrees else { return };
        let still_there = |path: &String| worktrees.iter().any(|w| &w.path == path && !w.missing);
        let target = match &wanted {
            Some(folder) => worktree_of(&worktrees, folder).map(|w| w.path.clone()),
            None => {
                let shown = self.worktree.clone().filter(still_there);
                shown.or_else(|| default_worktree(&worktrees))
            }
        };
        let row = target.as_ref().and_then(|t| worktrees.iter().find(|w| &w.path == t));
        let project = self.project.clone();
        self.git.update(cx, |git, cx| git.show(project, row, cx));
        let sig = row.map(|w| (w.head.clone(), w.dirty, w.ahead_default));
        if target != self.worktree {
            self.worktree = target;
            self.worktree_sig = sig;
            self.clear(cx);
            self.load_review(cx);
        } else if sig != self.worktree_sig {
            self.worktree_sig = sig;
            self.load_review(cx);
        }
    }

    /// Forgets the changes that were shown: those of the worktree that is set now come.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.review.clear();
        self.diff.clear();
        self.file = None;
        let scope = self.scope();
        self.pane.update(cx, |pane, cx| {
            pane.clear(cx);
            pane.set_viewed(scope);
        });
    }

    /// Asks for everything of the shown worktree again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_review(cx);
        self.git.update(cx, |git, cx| git.reload(cx));
    }

    fn load_review(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(worktree)) = (self.project.clone(), self.worktree.clone()) else {
            return;
        };
        let client = self.state.read(cx).client();
        load(
            self,
            cx,
            client,
            review_path(&project, &worktree),
            |v| &mut v.review,
            Self::on_review,
        );
    }

    fn on_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.review.value.clone() else {
            return;
        };
        let subjects = review.commits.iter().map(|c| c.subject.clone()).collect();
        self.git.update(cx, |git, _| git.set_commits(subjects));
        if !self.logged_review {
            self.logged_review = true;
            info!(
                "projects: review view built, {} files, {} commits, {} uncommitted",
                review.files.len(),
                review.commits.len(),
                review.dirty
            );
        }
        let error = self.review.error.clone();
        let nothing = format!("This worktree has no changes against {}.", base_of(&review));
        self.pane.update(cx, |pane, cx| {
            pane.set_empty("Nothing to review", nothing);
            pane.set_review(review, cx);
            pane.set_error(error, cx);
        });
    }

    /// Asks for the diff of `file`, which the pane shows.
    fn load_diff(&mut self, file: String, cx: &mut Context<Self>) {
        let (Some(project), Some(worktree)) = (self.project.clone(), self.worktree.clone()) else {
            return;
        };
        if self.pane.read(cx).rows().is_none() {
            // It has nothing of this file, so it is told every answer, also one like the last.
            self.diff.clear();
        }
        let client = self.state.read(cx).client();
        let path = diff_path(&project, &worktree, &file);
        self.file = Some(file);
        load(self, cx, client, path, |v| &mut v.diff, Self::on_diff);
    }

    fn on_diff(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else { return };
        let (diff, error) = (self.diff.value.clone(), self.diff.error.clone());
        let rows = self.pane.update(cx, |pane, cx| {
            match (diff, error) {
                (Some(diff), _) => pane.set_diff(&file, &diff, cx),
                (None, Some(error)) => pane.set_diff_error(&file, error, cx),
                (None, None) => {}
            }
            pane.rows()
        });
        if let (Some(rows), false) = (rows, self.logged_diff) {
            self.logged_diff = true;
            info!("projects: diff view built, {rows} lines");
        }
    }

    fn pick_worktree(&mut self, path: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.set_review_worktree(Some(path), cx));
    }

    fn scope(&self) -> Option<String> {
        Some(viewed_scope(self.project.as_deref()?, self.worktree.as_deref()?))
    }

    /// What stands over the files: the picker, and what the shown worktree is about once that is known.
    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let detail = self.data.read(cx).detail.value.clone();
        let worktrees = detail.as_ref().map(|d| d.worktrees.as_slice()).unwrap_or_default();
        let picker = self.picker(worktrees, &p, cx);
        let banner = self.review.value.clone().map(|review| {
            let scope = self.scope().unwrap_or_default();
            let marks = &self.state.read(cx).prefs.other;
            let viewed = review.files.iter().filter(|f| is_viewed(marks, &scope, f)).count();
            self.banner(&review, viewed, review.files.len(), &p, cx)
        });
        v_flex()
            .w_full()
            .gap(sp::S4)
            .child(picker)
            .children(banner)
            .into_any_element()
    }

    /// What stands under the header until the review is there.
    fn waiting(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let wanted = self.data.read(cx).review_worktree.clone();
        if let (None, Some(folder)) = (&self.worktree, wanted) {
            let text = format!(
                "No worktree of this project has the folder {}. Choose a worktree to see its changes.",
                style::tilde(&folder)
            );
            return widgets::empty_state(IconName::Folder, "Nothing to review", text, &p);
        }
        match self.review.error.clone() {
            Some(error) => widgets::empty_state(IconName::CircleAlert, "The review did not load", error, &p),
            None => v_flex()
                .gap(sp::S4)
                .child(Skeleton::new().h(px(64.)).w_full())
                .child(Skeleton::new().h(px(240.)).w_full())
                .into_any_element(),
        }
    }

    fn picker(&self, worktrees: &[Worktree], p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let chips: Vec<AnyElement> = worktrees
            .iter()
            .enumerate()
            .map(|(ix, wt)| {
                let selected = self.worktree.as_deref() == Some(wt.path.as_str());
                let path = wt.path.clone();
                let name = if wt.name.is_empty() {
                    style::base_name(&wt.path).to_string()
                } else {
                    wt.name.clone()
                };
                let tip = if wt.missing {
                    format!("{}\nFolder missing", style::tilde(&wt.path))
                } else {
                    style::tilde(&wt.path)
                };
                let (hover, accent, accent_soft) = (p.hover, p.accent, p.accent_soft);
                h_flex()
                    .id(("review-wt", ix))
                    .flex_none()
                    .h(style::CONTROL_SMALL)
                    .gap(sp::S2)
                    .px(sp::S4)
                    .rounded(style::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if selected { accent } else { p.hairline })
                    .when(selected, |s| s.bg(accent_soft))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .when(wt.missing, |s| s.opacity(0.45))
                    .when(!wt.missing && !selected, |s| {
                        s.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_worktree(path.clone(), cx)))
                    })
                    .child(
                        icons::dense_kit(if wt.kind == "main" {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .size(style::ICON_DENSE)
                        .text_color(p.dim),
                    )
                    .child(div().text_size(theme::LABEL).child(name))
                    .when(wt.dirty > 0, |s| {
                        s.child(div().size(style::DOT).rounded_full().bg(p.warn)).child(
                            div()
                                .text_size(theme::LABEL)
                                .text_color(p.dim)
                                .font_features(theme::tabular())
                                .child(wt.dirty.to_string()),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .id("review-picker")
            .flex_none()
            .w_full()
            .max_h(PICKER)
            .overflow_y_scroll()
            .child(h_flex().flex_wrap().gap(sp::S3).pb(sp::S1).children(chips))
            .into_any_element()
    }

    fn banner(&self, review: &Review, viewed: usize, total: usize, p: &Palette, cx: &App) -> AnyElement {
        let branch = review
            .branch
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| format!("detached at {}", style::short_sha(&review.head)));
        let base = base_of(review);
        let mut facts = vec![format!(
            "against {base} (merge-base {})",
            style::short_sha(&review.base)
        )];
        facts.push(format!(
            "{} {}",
            review.commits.len(),
            if review.commits.len() == 1 { "commit" } else { "commits" }
        ));
        // The review counts a new folder once, the button below takes each file in it.
        let uncommitted = self.git.read(cx).uncommitted().unwrap_or(review.dirty);
        if uncommitted > 0 {
            facts.push(format!("{uncommitted} uncommitted"));
        }
        let agent = review
            .commits
            .iter()
            .find_map(|c| c.agent.clone().filter(|a| !a.is_empty()));
        let fraction = if total == 0 { 0. } else { viewed as f32 / total as f32 };
        widgets::card(p)
            .w_full()
            .child(
                h_flex()
                    .gap(sp::S4)
                    .child(icons::git_branch().size(style::ICON).text_color(p.dim))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(branch),
                    )
                    .when_some(agent, |s, agent| s.child(style::agent_chip(&agent, p)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(format!("{viewed} of {total} viewed")),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .min_w(px(32.))
                            // It gives way before the name of the branch is cut.
                            .flex_shrink(100.)
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.hairline)
                            .child(div().h_full().w(relative(fraction)).rounded_full().bg(p.accent)),
                    ),
            )
            .child(
                div()
                    .pt(sp::S2)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(facts.join(" · ")),
            )
            .when(review.snapshot.as_ref().is_some_and(|s| !s.is_empty()), |s| {
                s.child(
                    div()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child("Uncommitted work is compared as a snapshot; the agent's index is untouched."),
                )
            })
            .child(self.git.clone())
            .into_any_element()
    }
}

/// What the changes of a worktree are measured against, in words.
fn base_of(review: &Review) -> String {
    let base = review.base_ref.clone().filter(|b| !b.is_empty());
    base.unwrap_or_else(|| "the default branch".into())
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(detail) = self.data.read(cx).detail.value.clone() else {
            return v_flex()
                .gap(sp::S4)
                .child(Skeleton::new().h(style::CONTROL_SMALL).w(px(360.)).max_w_full())
                .child(Skeleton::new().h(px(64.)).w_full())
                .into_any_element();
        };
        if detail.worktrees.iter().all(|w| w.missing) {
            return widgets::empty_state(
                IconName::Folder,
                "Nothing to review",
                "This project has no worktree on disk. Reviews compare a worktree with the default branch.",
                &p,
            );
        }
        let width = style::page_width(window, cx);
        self.pane.update(cx, |pane, _| pane.set_width(width));
        self.pane.clone().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value};

    use super::*;
    use crate::api::projects::ReviewFile;
    use crate::ui::projects::diff_pane::{VIEWED_KEY, set_viewed};

    #[test]
    fn viewed_marks_follow_the_file_content() {
        let mut other = Map::new();
        let a = ReviewFile {
            path: "src/a.rs".into(),
            status: "M".into(),
            additions: 3,
            deletions: 1,
            ..Default::default()
        };
        let scope = viewed_scope("p1", "/wt");
        assert!(!is_viewed(&other, &scope, &a));
        set_viewed(&mut other, &scope, &a, true);
        assert!(is_viewed(&other, &scope, &a));
        assert!(!is_viewed(&other, &viewed_scope("p1", "/other"), &a));
        let changed = ReviewFile {
            additions: 9,
            ..a.clone()
        };
        assert!(!is_viewed(&other, &scope, &changed), "a changed file reads unviewed");
        set_viewed(&mut other, &scope, &a, false);
        assert!(!is_viewed(&other, &scope, &a));
        assert_eq!(
            other.get(VIEWED_KEY),
            Some(&Value::Object(Map::new())),
            "empty scopes are dropped"
        );
        // A broken value is replaced, not a panic.
        other.insert(VIEWED_KEY.into(), Value::from(3));
        set_viewed(&mut other, &scope, &a, true);
        assert!(is_viewed(&other, &scope, &a));
    }

    #[test]
    fn a_folder_opens_the_worktree_it_is_in() {
        let wt = |path: &str, missing: bool| Worktree {
            path: path.into(),
            missing,
            ..Default::default()
        };
        let list = vec![
            wt("/src/app", false),
            wt("/src/app/.worktrees/fix", false),
            wt("/src/app/.worktrees/gone", true),
            wt("/src/app-feature", false),
        ];
        let found = |folder: &str| worktree_of(&list, folder).map(|w| w.path.as_str());
        assert_eq!(found("/src/app"), Some("/src/app"));
        assert_eq!(found("/src/app/pkg/ui"), Some("/src/app"));
        assert_eq!(found("/src/app-feature/pkg"), Some("/src/app-feature"));
        assert_eq!(
            found("/src/app/.worktrees/fix/pkg"),
            Some("/src/app/.worktrees/fix"),
            "not the one around it"
        );
        assert_eq!(found("/src/app/.worktrees/gone/pkg"), None);
        assert_eq!(found("/src/app/.worktrees/gone"), None);
        assert_eq!(found("/src/app-other"), None, "names that begin the same way");
        assert_eq!(found("/notes"), None);
    }

    #[test]
    fn a_folder_behind_a_link_is_in_its_worktree() {
        let dir = std::env::temp_dir().join(format!("argus-review-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real/app/pkg")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let path = dir.join("real/app").canonicalize().unwrap();
        let list = [Worktree {
            path: path.to_string_lossy().into_owned(),
            ..Default::default()
        }];
        let found = worktree_of(&list, &dir.join("link/app/pkg").to_string_lossy()).is_some();
        std::fs::remove_dir_all(&dir).ok();
        assert!(found);
    }

    #[test]
    fn the_default_worktree_has_work_to_review() {
        let wt = |path: &str, kind: &str, dirty: i64, missing: bool| Worktree {
            path: path.into(),
            kind: kind.into(),
            dirty,
            missing,
            ..Default::default()
        };
        let list = vec![
            wt("/main", "main", 0, false),
            wt("/gone", "linked", 5, true),
            wt("/codex", "codex", 2, false),
        ];
        assert_eq!(default_worktree(&list).as_deref(), Some("/codex"));
        assert_eq!(default_worktree(&list[..2]).as_deref(), Some("/main"));
        assert_eq!(default_worktree(&list[1..2]), None);
    }
}

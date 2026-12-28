//! Repository > Changes (the tab "Review" until 0.5.5): the work in one worktree before its pull request.
//!
//! - Worktree picker (chips); "Show its changes" in the Worktrees view preselects one, and a chat the
//!   one that its folder is in. A folder that is in none shows no changes: they would be others.
//! - Banner: branch, base (merge-base with the default branch), N commits, M uncommitted,
//!   "X of Y viewed" with a progress bar, and what can be done with the work (`git.rs`).
//! - File list: status letter, +/−, generated files (lockfiles, builds) folded, a Viewed mark per
//!   file. Viewed marks live in `AppState`'s prefs (`review_viewed`), keyed by project and
//!   worktree, and fingerprinted by status and +/− so a file that changes again reads unviewed.
//! - Unified diff of the selected file: old/new line numbers, add/del tinting, mono,
//!   virtualised (`uniform_list`, one row per line).
//!
//! Spec: DESIGN.md §2 and §4 (`review`, `review/diff`), `.notes/research_adar.md` §3 and §5.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, px, relative, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use serde_json::{Map, Value};

use super::data::{ProjectData, Remote, load};
use super::git::GitView;
use super::style::{self, icons, sp};
use crate::api::projects::{FileDiff, Review, ReviewFile, Worktree, diff_path, review_path};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets;

/// Prefs key of the viewed marks.
pub const VIEWED_KEY: &str = "review_viewed";
/// Three lines of worktrees, and a part of the fourth to say that there are more.
const PICKER: Pixels = px(116.);
/// Width of the file list.
const FILES_WIDTH: f32 = 300.;
/// Width of a line-number column.
const LINE_NO: f32 = 44.;

/// The viewed-marks key of a worktree of a project.
pub fn viewed_scope(project: &str, worktree: &str) -> String {
    format!("{project}\u{1f}{worktree}")
}

/// What a viewed mark remembers of a file: a file that changes again reads unviewed.
pub fn fingerprint(file: &ReviewFile) -> String {
    format!(
        "{}:{}:{}:{}",
        file.status,
        file.additions,
        file.deletions,
        file.old_path.as_deref().unwrap_or("")
    )
}

/// True when `file` is marked viewed in `prefs_other` under `scope`.
pub fn is_viewed(prefs_other: &Map<String, Value>, scope: &str, file: &ReviewFile) -> bool {
    prefs_other
        .get(VIEWED_KEY)
        .and_then(|v| v.get(scope))
        .and_then(|v| v.get(&file.path))
        .and_then(Value::as_str)
        == Some(fingerprint(file).as_str())
}

/// Marks or unmarks `file` in `prefs_other`; empty scopes are dropped.
pub fn set_viewed(prefs_other: &mut Map<String, Value>, scope: &str, file: &ReviewFile, viewed: bool) {
    let all = prefs_other
        .entry(VIEWED_KEY)
        .or_insert_with(|| Value::Object(Map::new()));
    if !all.is_object() {
        *all = Value::Object(Map::new());
    }
    let Some(all) = all.as_object_mut() else { return };
    let marks = all.entry(scope).or_insert_with(|| Value::Object(Map::new()));
    if !marks.is_object() {
        *marks = Value::Object(Map::new());
    }
    if let Some(marks) = marks.as_object_mut() {
        if viewed {
            marks.insert(file.path.clone(), Value::from(fingerprint(file)));
        } else {
            marks.remove(&file.path);
        }
        if marks.is_empty() {
            all.remove(scope);
        }
    }
}

/// One entry of the file list.
#[derive(Debug, Clone, PartialEq)]
enum FileEntry {
    /// Index into the review's files.
    File(usize),
    /// "N generated files" fold.
    Generated(usize),
}

/// One row of the diff view.
#[derive(Debug, Clone, PartialEq)]
enum DiffRow {
    Hunk(SharedString),
    Line {
        kind: LineKind,
        old: Option<i64>,
        new: Option<i64>,
        text: SharedString,
    },
    Note(SharedString),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Context,
    Add,
    Del,
}

fn diff_rows(diff: &FileDiff) -> Vec<DiffRow> {
    let mut rows = Vec::with_capacity(diff.hunks.iter().map(|h| h.lines.len() + 1).sum());
    for hunk in &diff.hunks {
        rows.push(DiffRow::Hunk(hunk.header.clone().into()));
        for line in &hunk.lines {
            let kind = match line.kind.as_str() {
                "add" => LineKind::Add,
                "del" => LineKind::Del,
                _ => LineKind::Context,
            };
            rows.push(DiffRow::Line {
                kind,
                old: line.old,
                new: line.new,
                text: line
                    .text
                    .replace('\t', "    ")
                    .trim_end_matches(['\n', '\r'])
                    .to_string()
                    .into(),
            });
        }
    }
    if diff.truncated {
        rows.push(DiffRow::Note(
            "The diff was cut here: the file is larger than the daemon sends.".into(),
        ));
    }
    rows
}

fn file_entries(review: &Review, show_generated: bool) -> Vec<FileEntry> {
    let mut entries: Vec<FileEntry> = (0..review.files.len())
        .filter(|ix| !review.files[*ix].generated)
        .map(FileEntry::File)
        .collect();
    let generated: Vec<usize> = (0..review.files.len())
        .filter(|ix| review.files[*ix].generated)
        .collect();
    if !generated.is_empty() {
        entries.push(FileEntry::Generated(generated.len()));
        if show_generated {
            entries.extend(generated.into_iter().map(FileEntry::File));
        }
    }
    entries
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
    /// Commit, Push and Create pull request, for the same worktree.
    git: Entity<GitView>,
    file: Option<String>,
    show_generated: bool,
    entries: Rc<Vec<FileEntry>>,
    entries_from: Option<Arc<Review>>,
    rows: Rc<Vec<DiffRow>>,
    rows_from: Option<Arc<FileDiff>>,
    files_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    logged_review: bool,
    logged_diff: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReviewView {
    /// With the project view's shared data.
    pub fn new(state: Entity<AppState>, data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&data, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        let git = cx.new(|cx| GitView::new(state.clone(), data.clone(), cx));
        let mut view = Self {
            state,
            data,
            project: None,
            worktree: None,
            worktree_sig: None,
            review: Remote::default(),
            diff: Remote::default(),
            git,
            file: None,
            show_generated: false,
            entries: Rc::new(Vec::new()),
            entries_from: None,
            rows: Rc::new(Vec::new()),
            rows_from: None,
            files_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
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
            self.review.clear();
            self.diff.clear();
            self.git.update(cx, |git, cx| git.show(None, None, cx));
            self.file = None;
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
            self.file = None;
            self.review.clear();
            self.diff.clear();
            self.load_review(cx);
        } else if sig != self.worktree_sig {
            self.worktree_sig = sig;
            self.load_review(cx);
        }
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
        self.entries = Rc::new(file_entries(&review, self.show_generated));
        self.entries_from = Some(review.clone());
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
        let keep = self
            .file
            .as_ref()
            .is_some_and(|f| review.files.iter().any(|r| &r.path == f));
        if keep {
            // The worktree moved: refresh the shown file's diff too.
            self.load_diff(cx);
        } else {
            let first = review
                .files
                .iter()
                .find(|f| !f.generated)
                .or_else(|| review.files.first())
                .map(|f| f.path.clone());
            self.select_file(first, cx);
        }
    }

    fn select_file(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.file == path && self.diff.value.is_some() {
            return;
        }
        self.file = path;
        self.diff.clear();
        self.rows = Rc::new(Vec::new());
        self.rows_from = None;
        self.diff_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.load_diff(cx);
        cx.notify();
    }

    fn load_diff(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(worktree), Some(file)) =
            (self.project.clone(), self.worktree.clone(), self.file.clone())
        else {
            return;
        };
        let binary = self
            .review
            .value
            .as_ref()
            .and_then(|r| r.files.iter().find(|f| f.path == file))
            .is_some_and(|f| f.binary);
        if binary {
            return;
        }
        let client = self.state.read(cx).client();
        load(
            self,
            cx,
            client,
            diff_path(&project, &worktree, &file),
            |v| &mut v.diff,
            Self::on_diff,
        );
    }

    fn on_diff(&mut self, _cx: &mut Context<Self>) {
        let Some(diff) = self.diff.value.clone() else { return };
        self.rows = Rc::new(diff_rows(&diff));
        self.rows_from = Some(diff);
        if !self.logged_diff {
            self.logged_diff = true;
            info!("projects: diff view built, {} lines", self.rows.len());
        }
    }

    fn pick_worktree(&mut self, path: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.set_review_worktree(Some(path), cx));
    }

    fn toggle_generated(&mut self, cx: &mut Context<Self>) {
        self.show_generated = !self.show_generated;
        if let Some(review) = self.review.value.clone() {
            self.entries = Rc::new(file_entries(&review, self.show_generated));
        }
        cx.notify();
    }

    fn scope(&self) -> Option<String> {
        Some(viewed_scope(self.project.as_deref()?, self.worktree.as_deref()?))
    }

    fn toggle_viewed(&mut self, file: ReviewFile, viewed: bool, cx: &mut Context<Self>) {
        let Some(scope) = self.scope() else { return };
        self.state.update(cx, |s, cx| {
            s.update_prefs(|prefs| set_viewed(&mut prefs.other, &scope, &file, viewed), cx)
        });
    }

    fn render_file_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = theme::palette(cx);
        let Some(review) = self.review.value.clone() else {
            return Vec::new();
        };
        let entries = self.entries.clone();
        let scope = self.scope().unwrap_or_default();
        let viewed: Vec<bool> = {
            let marks = &self.state.read(cx).prefs.other;
            range
                .clone()
                .map(|ix| match entries.get(ix) {
                    Some(FileEntry::File(fi)) => review.files.get(*fi).is_some_and(|f| is_viewed(marks, &scope, f)),
                    _ => false,
                })
                .collect()
        };
        let start = range.start;
        range
            .filter_map(|ix| entries.get(ix).map(|e| (ix, e)))
            .map(|(ix, entry)| match entry {
                FileEntry::Generated(count) => {
                    let open = self.show_generated;
                    let hover = p.hover;
                    h_flex()
                        .id(("review-generated", ix))
                        .w_full()
                        .h(style::FILE_ROW)
                        .px(sp::S4)
                        .gap(sp::S3)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_generated(cx)))
                        .child(
                            icons::dense_kit(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(style::ICON_DENSE),
                        )
                        .child(format!(
                            "{count} generated {} (lockfiles, builds)",
                            if *count == 1 { "file" } else { "files" }
                        ))
                        .into_any_element()
                }
                FileEntry::File(fi) => {
                    let file = &review.files[*fi];
                    self.file_row(ix, file, viewed[ix - start], &p, cx)
                }
            })
            .collect()
    }

    fn file_row(&self, ix: usize, file: &ReviewFile, viewed: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.file.as_deref() == Some(file.path.as_str());
        let letter = file.status.chars().next().unwrap_or('M');
        let letter_color = status_color(letter, p);
        let path = file.path.clone();
        let for_check = file.clone();
        let tip = match &file.old_path {
            Some(old) if !old.is_empty() => format!("{old} → {}", file.path),
            _ => file.path.clone(),
        };
        let (hover, accent_soft) = (p.hover, p.accent_soft);
        h_flex()
            .id(("review-file", ix))
            .w_full()
            .h(style::FILE_ROW)
            .px(sp::S4)
            .gap(sp::S3)
            .cursor_pointer()
            .when(selected, |s| s.bg(accent_soft))
            .when(!selected, |s| s.hover(move |s| s.bg(hover)))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.select_file(Some(path.clone()), cx)))
            .child(
                Checkbox::new(("review-viewed", ix))
                    .checked(viewed)
                    .small()
                    .tooltip("Viewed")
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        cx.stop_propagation();
                        this.toggle_viewed(for_check.clone(), *checked, cx)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .font_family(theme::mono(cx))
                    .text_size(theme::LABEL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(letter_color)
                    .child(letter.to_string()),
            )
            .child(
                style::file_name(&file.path, p)
                    .flex_1()
                    .when(viewed, |s| s.opacity(0.55)),
            )
            .child(changes(file, p))
            .into_any_element()
    }

    fn render_diff_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = theme::palette(cx);
        let mono = theme::mono(cx);
        let rows = self.rows.clone();
        let add_bg = style::alpha(style::success(&p), 0.10);
        let del_bg = style::alpha(p.bad, 0.10);
        range
            .filter_map(|ix| rows.get(ix).map(|r| (ix, r)))
            .map(|(ix, row)| {
                let base = h_flex()
                    .id(("diff-row", ix))
                    .w_full()
                    .h(style::DIFF_ROW)
                    .font_family(mono.clone())
                    .text_size(theme::MONO)
                    .whitespace_nowrap();
                match row {
                    DiffRow::Hunk(header) => base
                        .bg(p.hover)
                        .px(sp::S4)
                        .text_color(style::info(&p))
                        .child(div().truncate().child(header.clone()))
                        .into_any_element(),
                    DiffRow::Note(note) => base
                        .px(sp::S4)
                        .font_family(theme::FONT)
                        .text_size(theme::LABEL)
                        .text_color(p.warn)
                        .child(note.clone())
                        .into_any_element(),
                    DiffRow::Line { kind, old, new, text } => {
                        let (bg, sign, sign_color) = match kind {
                            LineKind::Add => (Some(add_bg), "+", style::success(&p)),
                            LineKind::Del => (Some(del_bg), "−", p.bad),
                            LineKind::Context => (None, " ", p.dim),
                        };
                        let number = |n: &Option<i64>| {
                            div()
                                .flex_none()
                                .w(px(LINE_NO))
                                .pr(sp::S3)
                                .flex()
                                .justify_end()
                                .text_color(p.dim)
                                .child(n.map(|n| n.to_string()).unwrap_or_default())
                        };
                        base.when_some(bg, |s, bg| s.bg(bg))
                            .child(number(old))
                            .child(number(new))
                            .child(div().flex_none().w(px(16.)).text_color(sign_color).child(sign))
                            .child(div().flex_1().min_w_0().overflow_hidden().child(text.clone()))
                            .into_any_element()
                    }
                }
            })
            .collect()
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

    fn banner(&self, review: &Review, viewed: usize, total: usize, p: &Palette, cx: &gpui::App) -> AnyElement {
        let branch = review
            .branch
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| format!("detached at {}", style::short_sha(&review.head)));
        let base = review
            .base_ref
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "the default branch".into());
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

    fn diff_pane(&mut self, review: &Review, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = self.file.clone() else {
            return widgets::empty_state(
                IconName::File,
                "Pick a file",
                "Choose a file on the left to see its diff.",
                p,
            );
        };
        let file = review.files.iter().find(|f| f.path == path).cloned();
        let header = h_flex()
            .h(px(32.))
            .px(sp::S4)
            .gap(sp::S4)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                style::file_name(&path, p)
                    .id("review-path")
                    .flex_1()
                    .font_family(theme::mono(cx))
                    .text_size(theme::MONO)
                    .tooltip(widgets::wide_tip(path.clone())),
            )
            .when_some(file.clone(), |s, f| s.child(changes(&f, p)))
            .when_some(file.clone(), |s, f| {
                let scope = self.scope().unwrap_or_default();
                let viewed = is_viewed(&self.state.read(cx).prefs.other, &scope, &f);
                s.child(
                    Button::new("review-mark-viewed")
                        .label(if viewed { "Viewed" } else { "Mark viewed" })
                        .dense()
                        .when(viewed, |b| b.ghost())
                        .when(!viewed, |b| b.outline())
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_viewed(f.clone(), !viewed, cx))),
                )
            });
        let body: AnyElement = if file.as_ref().is_some_and(|f| f.binary) {
            widgets::empty_state(IconName::File, "Binary file", "Binary files are not shown.", p)
        } else if self.rows_from.is_none() {
            match self.diff.error.clone() {
                Some(error) => {
                    widgets::empty_state(IconName::CircleAlert, "The diff did not load", error.to_string(), p)
                }
                None => v_flex()
                    .p(sp::S4)
                    .gap(sp::S3)
                    .children((0..10).map(|i| Skeleton::new().h(px(10.)).w(px(180. + 60. * (i % 4) as f32))))
                    .into_any_element(),
            }
        } else if self.rows.is_empty() {
            widgets::empty_state(
                IconName::File,
                "No changes in this file",
                "Only the mode or the name changed.",
                p,
            )
        } else {
            let list = uniform_list(
                "review-diff",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| this.render_diff_rows(range, cx)),
            )
            .track_scroll(&self.diff_scroll)
            .size_full();
            div()
                .id("review-diff-scroll")
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .vertical_scrollbar(&self.diff_scroll)
                .into_any_element()
        };
        v_flex().size_full().child(header).child(body).into_any_element()
    }
}

fn status_color(letter: char, p: &Palette) -> Hsla {
    match letter {
        'A' => style::success(p),
        'D' => p.bad,
        'M' => p.warn,
        'R' | 'C' => style::info(p),
        _ => p.dim,
    }
}

fn changes(file: &ReviewFile, p: &Palette) -> AnyElement {
    h_flex()
        .flex_none()
        .gap(sp::S2)
        .text_size(theme::LABEL)
        .font_features(theme::tabular())
        .when(file.binary, |s| s.child(div().text_color(p.dim).child("binary")))
        .when(!file.binary, |s| {
            s.child(
                div()
                    .text_color(style::success(p))
                    .child(format!("+{}", file.additions)),
            )
            .child(div().text_color(p.bad).child(format!("−{}", file.deletions)))
        })
        .into_any_element()
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        // Too narrow for the files beside the diff: one above the other, and the page scrolls.
        let narrow = style::page_width(window, cx) < FILES_WIDTH + 300.;
        let worktrees = self.data.read(cx).detail.value.as_ref().map(|d| d.worktrees.clone());
        let Some(worktrees) = worktrees else {
            return v_flex()
                .gap(sp::S4)
                .child(Skeleton::new().h(style::CONTROL_SMALL).w(px(360.)).max_w_full())
                .child(Skeleton::new().h(px(64.)).w_full())
                .into_any_element();
        };
        if worktrees.iter().all(|w| w.missing) {
            return widgets::empty_state(
                IconName::Folder,
                "Nothing to review",
                "This project has no worktree on disk. Reviews compare a worktree with the default branch.",
                &p,
            );
        }
        let picker = self.picker(&worktrees, &p, cx);
        let wanted = self.data.read(cx).review_worktree.clone();
        if let (None, Some(folder)) = (&self.worktree, wanted) {
            let text = format!(
                "No worktree of this project has the folder {}. Choose a worktree to see its changes.",
                style::tilde(&folder)
            );
            return v_flex()
                .size_full()
                .gap(sp::S4)
                .child(picker)
                .child(widgets::empty_state(IconName::Folder, "Nothing to review", text, &p))
                .into_any_element();
        }
        let Some(review) = self.review.value.clone() else {
            let body = match self.review.error.clone() {
                Some(error) => {
                    widgets::empty_state(IconName::CircleAlert, "The review did not load", error.to_string(), &p)
                }
                None => v_flex()
                    .gap(sp::S4)
                    .child(Skeleton::new().h(px(64.)).w_full())
                    .child(Skeleton::new().h(px(240.)).w_full())
                    .into_any_element(),
            };
            return v_flex()
                .size_full()
                .gap(sp::S4)
                .child(picker)
                .child(body)
                .into_any_element();
        };
        if self.entries_from.as_ref().is_none_or(|e| !Arc::ptr_eq(e, &review)) {
            self.entries = Rc::new(file_entries(&review, self.show_generated));
            self.entries_from = Some(review.clone());
        }
        let (viewed, total) = {
            let scope = self.scope().unwrap_or_default();
            let marks = &self.state.read(cx).prefs.other;
            let viewed = review.files.iter().filter(|f| is_viewed(marks, &scope, f)).count();
            (viewed, review.files.len())
        };
        let banner = self.banner(&review, viewed, total, &p, cx);
        if review.files.is_empty() {
            let base = review.base_ref.clone().unwrap_or_else(|| "the default branch".into());
            return v_flex()
                .size_full()
                .gap(sp::S4)
                .child(picker)
                .child(banner)
                .child(widgets::empty_state(
                    IconName::CircleCheck,
                    "Nothing to review",
                    format!("This worktree has no changes against {base}."),
                    &p,
                ))
                .into_any_element();
        }
        let files_list = uniform_list(
            "review-files",
            self.entries.len(),
            cx.processor(|this, range: Range<usize>, _window, cx| this.render_file_rows(range, cx)),
        )
        .track_scroll(&self.files_scroll)
        .size_full();
        let files = widgets::pane(&p).flex_none().child(
            div()
                .id("review-files-scroll")
                .relative()
                .size_full()
                .py(sp::S2)
                .child(files_list)
                .vertical_scrollbar(&self.files_scroll),
        );
        let diff = widgets::pane(&p).child(self.diff_pane(&review, &p, cx));
        let stale = self.review.error.is_some();
        if narrow {
            let rows = self.entries.len().clamp(1, 6) as f32;
            return div()
                .id("review-page")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .w_full()
                        .gap(sp::S4)
                        .child(picker)
                        .child(banner)
                        .child(files.w_full().h(style::FILE_ROW * rows + sp::S5))
                        .child(diff.w_full().flex_none().h(px(360.)))
                        .when(stale, |s| s.opacity(0.8)),
                )
                .into_any_element();
        }
        v_flex()
            .size_full()
            .gap(sp::S4)
            .child(picker)
            .child(banner)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(sp::S5)
                    .child(files.w(px(FILES_WIDTH)).h_full())
                    .child(diff.flex_1().min_w_0().h_full()),
            )
            .when(stale, |s| s.opacity(0.8))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::projects::{DiffLine, Hunk};

    fn file(path: &str, generated: bool) -> ReviewFile {
        ReviewFile {
            path: path.into(),
            status: "M".into(),
            additions: 3,
            deletions: 1,
            generated,
            ..Default::default()
        }
    }

    #[test]
    fn generated_files_are_folded_at_the_end() {
        let review = Review {
            files: vec![
                file("Cargo.lock", true),
                file("src/a.rs", false),
                file("dist/x.js", true),
            ],
            ..Default::default()
        };
        assert_eq!(
            file_entries(&review, false),
            vec![FileEntry::File(1), FileEntry::Generated(2)]
        );
        assert_eq!(
            file_entries(&review, true),
            vec![
                FileEntry::File(1),
                FileEntry::Generated(2),
                FileEntry::File(0),
                FileEntry::File(2)
            ]
        );
    }

    #[test]
    fn viewed_marks_follow_the_file_content() {
        let mut other = Map::new();
        let a = file("src/a.rs", false);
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
    fn diff_rows_flatten_hunks() {
        let diff = FileDiff {
            path: "a.rs".into(),
            truncated: true,
            hunks: vec![Hunk {
                header: "@@ -1,2 +1,2 @@".into(),
                lines: vec![
                    DiffLine {
                        kind: "ctx".into(),
                        old: Some(1),
                        new: Some(1),
                        text: "fn main() {\n".into(),
                    },
                    DiffLine {
                        kind: "del".into(),
                        old: Some(2),
                        new: None,
                        text: "\told();".into(),
                    },
                    DiffLine {
                        kind: "add".into(),
                        old: None,
                        new: Some(2),
                        text: "    new();".into(),
                    },
                ],
            }],
        };
        let rows = diff_rows(&diff);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0], DiffRow::Hunk("@@ -1,2 +1,2 @@".into()));
        assert_eq!(
            rows[1],
            DiffRow::Line {
                kind: LineKind::Context,
                old: Some(1),
                new: Some(1),
                text: "fn main() {".into()
            }
        );
        let DiffRow::Line { kind, text, .. } = &rows[2] else {
            panic!("line")
        };
        assert_eq!((*kind, text.as_ref()), (LineKind::Del, "    old();"));
        assert!(matches!(rows[4], DiffRow::Note(_)));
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

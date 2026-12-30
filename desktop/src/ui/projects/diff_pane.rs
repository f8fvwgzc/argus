//! Changed files and the diff of the chosen one, for every page that has some to show: the list of files at
//! the left and the lines at the right, or one above the other where there is no room.
//!
//! - **The owner brings the answers.** [`DiffPane::set_review`] and [`DiffPane::set_diff`] take what the engine
//!   says, and [`DiffEvent::Wanted`] names the file whose diff is needed. Where they come from and how often
//!   is not known here.
//! - File list: status letter, +/−, generated files (lockfiles, builds) folded under the others.
//! - Unified diff of the chosen file: old/new line numbers, add/del tinting, mono, virtualised
//!   (`uniform_list`, one row per line). Of a binary file only the name is shown.
//! - A Viewed mark per file, when the owner has a place for them ([`DiffPane::set_viewed`]). They live in
//!   `AppState`'s prefs (`review_viewed`), fingerprinted by status and +/− so a file that changes again reads
//!   unviewed.
//! - **Several places** ([`DiffPane::set_groups`]): the files of more than one repository in one list, each
//!   under its name. A file is known by [`file_key`] then, for two repositories can have the same path.
//! - **Live** ([`DiffPane::live`]): somebody works on the files while one reads, and an answer comes every few
//!   seconds. The chosen file stays chosen, and says so when it is gone. The lines one reads stay where they
//!   are on the screen when others come or go above them. A file that changed since one looked has a dot.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, div, point, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use serde_json::{Map, Value};

use super::style::{self, icons, sp};
use crate::api::projects::{FileDiff, Review, ReviewFile};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::{parts, widgets};

/// Prefs key of the viewed marks.
pub const VIEWED_KEY: &str = "review_viewed";
/// Width of the file list.
const FILES_WIDTH: f32 = 300.;
/// The least width of a diff beside it.
const DIFF_WIDTH: f32 = 300.;
/// Width of a line-number column.
const LINE_NO: f32 = 44.;

/// What a mark remembers of a file, to tell that it changed since. Of the content only the number of lines
/// is known here: an edit that leaves it the same is not seen. The prefs keep it, so its form stays.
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

/// Several places are shown together, such as the repositories of a branch: what a file of one of them is
/// called in this pane, in [`DiffEvent::Wanted`] and in [`DiffPane::set_diff`].
pub fn file_key(group: &str, path: &str) -> String {
    format!("{group}/{path}")
}

/// The group and the path of a [`file_key`].
pub fn split_key(key: &str) -> Option<(&str, &str)> {
    key.split_once('/')
}

/// One of the places that are shown together, with its changed files.
#[derive(Debug, Clone)]
pub struct Group {
    /// Tells it from the others; there is no `/` in it.
    pub key: String,
    /// Its name over its files.
    pub name: SharedString,
    pub review: Arc<Review>,
    /// The files are those of an earlier look, before anybody opened this list: what the next
    /// answer has beside them is not news.
    pub old: bool,
}

/// Where the files of a group are in the list of all files.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    key: String,
    name: SharedString,
    files: Range<usize>,
    /// Changed files that are not in the list.
    more: i64,
    old: bool,
}

/// The files of all groups in one list, each named by its [`file_key`], and which are whose.
fn together(groups: Vec<Group>) -> (Review, Vec<Part>) {
    let mut all = Review::default();
    let mut parts = Vec::with_capacity(groups.len());
    for group in groups {
        let from = all.files.len();
        all.files.extend(group.review.files.iter().map(|file| ReviewFile {
            path: file_key(&group.key, &file.path),
            old_path: file.old_path.as_deref().map(|old| file_key(&group.key, old)),
            ..file.clone()
        }));
        parts.push(Part {
            files: from..all.files.len(),
            more: group.review.more,
            old: group.old,
            key: group.key,
            name: group.name,
        });
    }
    (all, parts)
}

/// One entry of the file list.
#[derive(Debug, Clone, PartialEq)]
enum FileEntry {
    /// The name of a group, an index into the groups.
    Head(usize),
    /// Index into the review's files.
    File(usize),
    /// "N generated files" fold.
    Generated(usize),
    /// So many files more are changed: the engine cut the list.
    More(i64),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LineKind {
    Context,
    Add,
    Del,
}

/// Said over the lines of a file in which values are hidden.
const MASKED: &str = "Values that look like passwords or keys are hidden here.";

fn diff_rows(diff: &FileDiff) -> Vec<DiffRow> {
    let mut rows = Vec::with_capacity(diff.hunks.iter().map(|h| h.lines.len() + 1).sum::<usize>() + 1);
    if diff.masked && !diff.hunks.is_empty() {
        rows.push(DiffRow::Note(MASKED.into()));
    }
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

/// Why a file is only named: the engine gives the end of the sentence.
fn only_named(why: &str) -> (SharedString, SharedString) {
    ("Not shown".into(), format!("Only its name is told: {why}.").into())
}

/// What stands in the place of the lines of a diff that has none: a title and a sentence.
fn without_lines(diff: &FileDiff) -> (SharedString, SharedString) {
    match (&diff.not_shown, diff.masked) {
        (Some(why), _) => only_named(why),
        // The list counts such a line, the diff cannot show it.
        (None, true) => ("Only hidden values changed".into(), MASKED.into()),
        (None, false) => (
            "No changes in this file".into(),
            "Only the mode or the name changed.".into(),
        ),
    }
}

/// The rows of the list: the files, those that were generated folded under the others; with several groups
/// each has its own under its name.
fn file_entries(review: &Review, parts: &[Part], show_generated: bool) -> Vec<FileEntry> {
    let list = |files: Range<usize>, entries: &mut Vec<FileEntry>| {
        let (generated, written): (Vec<usize>, Vec<usize>) = files.partition(|ix| review.files[*ix].generated);
        entries.extend(written.into_iter().map(FileEntry::File));
        if !generated.is_empty() {
            entries.push(FileEntry::Generated(generated.len()));
            if show_generated {
                entries.extend(generated.into_iter().map(FileEntry::File));
            }
        }
    };
    let mut entries = Vec::with_capacity(review.files.len() + parts.len());
    if parts.is_empty() {
        list(0..review.files.len(), &mut entries);
    }
    for (ix, part) in parts.iter().enumerate() {
        entries.push(FileEntry::Head(ix));
        list(part.files.clone(), &mut entries);
        entries.extend((part.more > 0).then_some(FileEntry::More(part.more)));
    }
    entries
}

/// The entries of a list by what tells them apart.
fn names<'a>(review: &'a Review, parts: &'a [Part], entries: &[FileEntry]) -> Vec<&'a str> {
    let name = |entry: &FileEntry| match entry {
        // A file of the group has more than its key.
        FileEntry::Head(ix) => parts[*ix].key.as_str(),
        FileEntry::File(ix) => review.files[*ix].path.as_str(),
        // No file has this path.
        FileEntry::Generated(_) | FileEntry::More(_) => "",
    };
    entries.iter().map(name).collect()
}

/// The rows of a diff by what they say, without the line numbers: those change with every line that comes above.
fn words(rows: &[DiffRow]) -> Vec<(Option<LineKind>, &str)> {
    rows.iter()
        .map(|row| match row {
            // `@@ -1,22 +1,24 @@ fn main()`: what stays is the end.
            DiffRow::Hunk(header) => (None, header.splitn(3, "@@").nth(2).unwrap_or_default()),
            DiffRow::Line { kind, text, .. } => (Some(*kind), text.as_ref()),
            DiffRow::Note(note) => (None, note.as_ref()),
        })
        .collect()
}

/// By how many rows what one reads has moved from `old` to `new`; `seen` are the rows of `old` on the screen.
/// A row is known by what it says, and only where it is there once: a `}` can be any of them.
///
/// The upper rows decide, once two that follow each other agree: a line alone can have gone to another
/// place. When nothing of what was seen is left, the nearest row that is still there says it, first one above.
fn moved<K: Eq + Hash>(old: &[K], new: &[K], seen: Range<usize>) -> isize {
    fn once<K: Eq + Hash>(rows: &[K]) -> HashMap<&K, usize> {
        let mut places: HashMap<&K, Option<usize>> = HashMap::with_capacity(rows.len());
        for (ix, row) in rows.iter().enumerate() {
            places.entry(row).and_modify(|place| *place = None).or_insert(Some(ix));
        }
        places
            .into_iter()
            .filter_map(|(row, place)| Some((row, place?)))
            .collect()
    }
    let now = once(new);
    let mut by: Vec<Option<isize>> = vec![None; old.len()];
    for (row, ix) in once(old) {
        by[ix] = now.get(row).map(|to| *to as isize - ix as isize);
    }
    let start = seen.start.min(old.len());
    let end = seen.end.clamp(start, old.len());
    let known: Vec<isize> = by[start..end].iter().flatten().copied().collect();
    let agreed = known.windows(2).find(|two| two[0] == two[1]).map(|two| two[0]);
    let above = || by[..start].iter().rev().flatten().next().copied();
    let below = || by[end..].iter().flatten().next().copied();
    agreed
        .or(known.first().copied())
        .or_else(above)
        .or_else(below)
        .unwrap_or(0)
}

/// Scrolls a list along with what one reads in it, when `new` comes in the place of `old`. Its rows are `row`
/// high. The list itself keeps the place between its two ends, when it is drawn next.
fn keep_place<K: Eq + Hash>(scroll: &UniformListScrollHandle, row: Pixels, old: &[K], new: &[K]) {
    let state = scroll.0.borrow();
    let at = state.base_handle.offset();
    let height = state.last_item_size.map_or(row, |size| size.item.height);
    let first = (-at.y / row).max(0.) as usize;
    let last = ((height - at.y) / row).ceil().max(0.) as usize;
    let by = moved(old, new, first..last);
    state.base_handle.set_offset(point(at.x, at.y - row * by as f32));
}

/// What each file was like when one looked last, by its path.
#[derive(Debug, Default)]
struct Looked(HashMap<String, String>);

impl Looked {
    fn at(&mut self, file: &ReviewFile) {
        self.0.insert(file.path.clone(), fingerprint(file));
    }

    /// It changed since, or was not there.
    fn changed(&self, file: &ReviewFile) -> bool {
        self.0.get(&file.path) != Some(&fingerprint(file))
    }
}

/// What is shown, apart from the window: the files, the chosen one, its lines, and how far one has scrolled.
#[derive(Default)]
struct Shown {
    live: bool,
    review: Option<Arc<Review>>,
    /// The places the files of `review` are of, when there are several.
    parts: Vec<Part>,
    /// The rows of the list, made of `review`.
    entries: Rc<Vec<FileEntry>>,
    show_generated: bool,
    /// The chosen file. Live it can be one that is gone.
    file: Option<String>,
    /// A person chose it.
    picked: bool,
    /// The lines of its diff; none until they have come.
    rows: Option<Rc<Vec<DiffRow>>>,
    /// Said while there are no lines in them.
    instead: (SharedString, SharedString),
    /// Why they did not come.
    error: Option<SharedString>,
    /// Kept only while it is live.
    looked: Looked,
    files_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
}

impl Shown {
    /// The chosen file as the list has it.
    fn chosen(&self) -> Option<&ReviewFile> {
        let (review, path) = (self.review.as_ref()?, self.file.as_deref()?);
        review.files.iter().find(|f| f.path == path)
    }

    /// The name of the group a file is in, when there are groups, and its path in it.
    fn place<'a>(&'a self, path: &'a str) -> (Option<&'a SharedString>, &'a str) {
        let of = |(key, file)| Some((self.parts.iter().find(|part| part.key == key)?, file));
        match split_key(path).and_then(of) {
            Some((part, file)) => (Some(&part.name), file),
            None => (None, path),
        }
    }

    /// A file was chosen that is not in the list any more.
    fn is_gone(&self) -> bool {
        self.review.is_some() && self.file.is_some() && self.chosen().is_none()
    }

    /// The file has a dot in the list.
    fn is_marked(&self, file: &ReviewFile) -> bool {
        self.live && self.looked.changed(file)
    }

    /// Notes that one sees the chosen file, and says for which file a diff is needed.
    fn look(&mut self) -> Option<String> {
        let file = self.chosen()?.clone();
        if self.live {
            self.looked.at(&file);
        }
        (!file.binary).then_some(file.path)
    }

    /// Chooses a file; the lines of the one before go. Returns the file whose diff is needed.
    fn choose(&mut self, path: Option<String>) -> Option<String> {
        self.file = path;
        self.rows = None;
        self.error = None;
        self.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.look()
    }

    /// Takes a list of files. The chosen file stays when it is still there, else the first one is chosen.
    /// Live it also stays when it is gone, unless all files were gone: nobody waits for it then. Returns the
    /// file whose diff is needed, also for one that stays: its lines may be others now.
    fn take_review(&mut self, review: Arc<Review>) -> Option<String> {
        self.take(review, Vec::new())
    }

    /// The same for the files of several places. One that was not there before, or only as an earlier look
    /// left it, is not news as a whole: its answer came later than that of the others.
    fn take(&mut self, review: Arc<Review>, parts: Vec<Part>) -> Option<String> {
        let entries = file_entries(&review, &parts, self.show_generated);
        if self.live {
            match &self.review {
                None => review.files.iter().for_each(|file| self.looked.at(file)),
                Some(before) => {
                    let first = |part: &&Part| !self.parts.iter().any(|known| known.key == part.key && !known.old);
                    for part in parts.iter().filter(first) {
                        review.files[part.files.clone()]
                            .iter()
                            .for_each(|file| self.looked.at(file));
                    }
                    // At its top the list stays there: a file that comes in above the others is seen.
                    if self.files_scroll.0.borrow().base_handle.offset().y < Pixels::ZERO {
                        keep_place(
                            &self.files_scroll,
                            style::FILE_ROW,
                            &names(before, &self.parts, &self.entries),
                            &names(&review, &parts, &entries),
                        );
                    }
                }
            }
        }
        // Live a renamed file is still the one that is read.
        let renamed = |path: &str| {
            let mut files = review.files.iter().filter(|f| self.live && f.status.starts_with('R'));
            files
                .find(|f| f.old_path.as_deref() == Some(path))
                .map(|f| f.path.clone())
        };
        let had_files = self.review.as_ref().is_some_and(|before| !before.files.is_empty());
        // The files of a place that stands before the others came later: until a person chose a file,
        // the first one of the list is shown.
        let before = parts.first().map(|part| &part.key) != self.parts.first().map(|part| &part.key);
        let first_again = self.live && !self.picked && before && !parts.is_empty();
        let stays = self.file.clone().filter(|_| !first_again).and_then(|path| {
            if review.files.iter().any(|f| f.path == path) {
                return Some(path);
            }
            renamed(&path).or_else(|| (self.live && had_files).then_some(path))
        });
        let first = review
            .files
            .iter()
            .find(|f| !f.generated)
            .or_else(|| review.files.first())
            .map(|f| f.path.clone());
        self.entries = Rc::new(entries);
        self.parts = parts;
        self.review = Some(review);
        match stays {
            Some(path) => {
                self.file = Some(path);
                self.look()
            }
            None => self.choose(first),
        }
    }

    /// Takes the diff of `path`; false when that is not the chosen file any more.
    fn take_diff(&mut self, path: &str, diff: &FileDiff) -> bool {
        if self.file.as_deref() != Some(path) {
            return false;
        }
        let rows = diff_rows(diff);
        if let Some(before) = self.rows.as_deref().filter(|_| self.live) {
            keep_place(&self.diff_scroll, style::DIFF_ROW, &words(before), &words(&rows));
        }
        self.instead = without_lines(diff);
        self.rows = Some(Rc::new(rows));
        self.error = None;
        true
    }

    /// Forgets the files, the marks and the lines. Whether the generated files are listed stays as it is.
    fn clear(&mut self) {
        self.review = None;
        self.parts = Vec::new();
        self.entries = Rc::default();
        self.file = None;
        self.picked = false;
        self.rows = None;
        self.error = None;
        self.looked = Looked::default();
        if self.live {
            self.files_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn toggle_generated(&mut self) {
        self.show_generated = !self.show_generated;
        if let Some(review) = &self.review {
            self.entries = Rc::new(file_entries(review, &self.parts, self.show_generated));
        }
    }
}

/// What the pane needs from its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffEvent {
    /// The diff of this file: it was chosen, or a newer list has come and its lines may be others now.
    /// [`DiffPane::set_diff`] or [`DiffPane::set_diff_error`] answers it.
    Wanted(String),
}

impl EventEmitter<DiffEvent> for DiffPane {}

/// Draws a part that is the owner's.
type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// The changed files and the diff of the chosen one. It fills the room it is given, and that needs a height.
pub struct DiffPane {
    state: Entity<AppState>,
    shown: Shown,
    header: Option<Draw>,
    waiting: Option<Draw>,
    /// Where the viewed marks of these files are kept.
    viewed: Option<String>,
    /// Said when no file changed: a title and a sentence.
    empty: (SharedString, SharedString),
    /// Said of a file that is only named, when the owner has other words for it.
    not_shown: Option<SharedString>,
    /// Why the last list did not come.
    error: Option<SharedString>,
    /// One above the other.
    stacked: bool,
    _subscription: Subscription,
}

impl DiffPane {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            shown: Shown::default(),
            header: None,
            waiting: None,
            viewed: None,
            empty: ("No changes".into(), "No file is changed here.".into()),
            not_shown: None,
            error: None,
            stacked: false,
            _subscription: subscription,
        }
    }

    /// For changes that go on while one reads (see the head of this file). Without it a newer answer takes
    /// the place of the one before, as after a click on Refresh.
    pub fn live(mut self) -> Self {
        self.shown.live = true;
        self
    }

    /// Sets what stands over the files: a title, buttons. It is drawn while the pane is, so it may read and
    /// change its owner, but not this pane. Where there is little room it scrolls with the files.
    pub fn set_header(&mut self, header: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) {
        self.header = Some(Rc::new(header));
    }

    /// Sets what stands under the header until there is a list of files, or when it did not come. Without it
    /// the pane shows grey bars, or the words of [`set_error`](Self::set_error).
    pub fn set_waiting(&mut self, waiting: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) {
        self.waiting = Some(Rc::new(waiting));
    }

    /// Gives every file a Viewed mark, kept under `scope` in the prefs: a name for whose changes these are.
    /// `None`: no marks, as at first.
    pub fn set_viewed(&mut self, scope: Option<String>) {
        self.viewed = scope;
    }

    /// Sets what is said when no file changed.
    pub fn set_empty(&mut self, title: impl Into<SharedString>, text: impl Into<SharedString>) {
        self.empty = (title.into(), text.into());
    }

    /// Sets what is said of a file that comes as `binary`, where that can also mean something else: that its
    /// name says it holds secrets, for one.
    pub fn set_not_shown(&mut self, text: impl Into<SharedString>) {
        self.not_shown = Some(text.into());
    }

    /// The room the owner has for the pane, told each time it draws itself: with too little the diff stands
    /// under the files and the pane scrolls as one page.
    pub fn set_width(&mut self, width: f32) {
        self.stacked = width < FILES_WIDTH + DIFF_WIDTH;
    }

    /// Forgets everything that was fed: the changes of another place come.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.shown.clear();
        self.error = None;
        cx.notify();
    }

    /// Takes the list of files, and asks for the diff of the chosen one ([`DiffEvent::Wanted`]).
    pub fn set_review(&mut self, review: Arc<Review>, cx: &mut Context<Self>) {
        self.error = None;
        let wanted = self.shown.take_review(review);
        self.ask(wanted, cx);
    }

    /// Takes the files of several places as one list, each place under its name, in this order. A file is
    /// asked for by its [`file_key`]. A place whose answer has not come yet is left out until it has.
    pub fn set_groups(&mut self, groups: Vec<Group>, cx: &mut Context<Self>) {
        self.error = None;
        let (review, parts) = together(groups);
        let wanted = self.shown.take(Arc::new(review), parts);
        self.ask(wanted, cx);
    }

    /// Why the list did not come. What was there before stays and is shown dimmed.
    pub fn set_error(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        self.error = why;
        cx.notify();
    }

    /// Takes the diff of the file that was asked for as `path`. One that comes late, when another file is
    /// chosen, is left out.
    pub fn set_diff(&mut self, path: &str, diff: &FileDiff, cx: &mut Context<Self>) {
        if self.shown.take_diff(path, diff) {
            cx.notify();
        }
    }

    /// Why the diff of `path` did not come. It is said when there are no lines of it from before; live those
    /// are shown dimmed.
    pub fn set_diff_error(&mut self, path: &str, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        if self.shown.file.as_deref() == Some(path) {
            self.shown.error = Some(why.into());
            cx.notify();
        }
    }

    /// The chosen file, also when it is gone from the list.
    pub fn file(&self) -> Option<&str> {
        self.shown.file.as_deref()
    }

    /// The chosen file while the list has it and it has lines: its diff can become another one.
    pub fn read(&self) -> Option<&str> {
        let file = self.shown.chosen().filter(|file| !file.binary)?;
        Some(file.path.as_str())
    }

    /// How many rows the diff of the chosen file has; `None` until it has come.
    pub fn rows(&self) -> Option<usize> {
        self.shown.rows.as_ref().map(|rows| rows.len())
    }

    /// Chooses a file, as a click on it does.
    pub fn choose(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.shown.file.as_deref() == Some(path) && self.shown.rows.is_some() {
            return;
        }
        self.shown.picked = true;
        let wanted = self.shown.choose(Some(path.to_string()));
        self.ask(wanted, cx);
    }

    fn ask(&mut self, wanted: Option<String>, cx: &mut Context<Self>) {
        if let Some(path) = wanted {
            cx.emit(DiffEvent::Wanted(path));
        }
        cx.notify();
    }

    fn toggle_viewed(&mut self, file: ReviewFile, viewed: bool, cx: &mut Context<Self>) {
        let Some(scope) = self.viewed.clone() else { return };
        self.state.update(cx, |s, cx| {
            s.update_prefs(|prefs| set_viewed(&mut prefs.other, &scope, &file, viewed), cx)
        });
    }

    /// Whether the file is marked viewed; `None` when the files have no such marks.
    fn viewed(&self, file: &ReviewFile, cx: &App) -> Option<bool> {
        let scope = self.viewed.as_deref()?;
        Some(is_viewed(&self.state.read(cx).prefs.other, scope, file))
    }

    fn render_file_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = theme::palette(cx);
        let Some(review) = self.shown.review.clone() else {
            return Vec::new();
        };
        let entries = self.shown.entries.clone();
        range
            .filter_map(|ix| entries.get(ix).map(|e| (ix, e)))
            .map(|(ix, entry)| match entry {
                FileEntry::Head(part) => group_head(&self.shown.parts[*part], &p),
                FileEntry::More(count) => h_flex()
                    .w_full()
                    .h(style::FILE_ROW)
                    .px(sp::S4)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(format!("{count} more are not listed"))
                    .into_any_element(),
                FileEntry::Generated(count) => {
                    let open = self.shown.show_generated;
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shown.toggle_generated();
                            cx.notify();
                        }))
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
                FileEntry::File(fi) => self.file_row(ix, &review.files[*fi], &p, cx),
            })
            .collect()
    }

    fn file_row(&self, ix: usize, file: &ReviewFile, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.shown.file.as_deref() == Some(file.path.as_str());
        let (viewed, marked) = (self.viewed(file, cx), self.shown.is_marked(file));
        let letter = file.status.chars().next().unwrap_or('M');
        let letter_color = status_color(letter, p);
        let path = file.path.clone();
        let for_check = file.clone();
        let shown = self.shown.place(&file.path).1;
        let mut tip = match &file.old_path {
            Some(old) if !old.is_empty() => format!("{} → {shown}", self.shown.place(old).1),
            _ => shown.to_string(),
        };
        if marked {
            tip += "\nChanged since you looked";
        }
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
            .on_click(cx.listener(move |this, _, _, cx| this.choose(&path, cx)))
            .when_some(viewed, |s, viewed| {
                s.child(
                    Checkbox::new(("review-viewed", ix))
                        .checked(viewed)
                        .small()
                        .tooltip("Viewed")
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            cx.stop_propagation();
                            this.toggle_viewed(for_check.clone(), *checked, cx)
                        })),
                )
            })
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
                style::file_name(shown, p)
                    .flex_1()
                    .when(viewed == Some(true), |s| s.opacity(0.55)),
            )
            .when(marked, |s| s.child(parts::dot(style::info(p))))
            .child(self.changes(file, p))
            .into_any_element()
    }

    fn render_diff_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = theme::palette(cx);
        let mono = theme::mono(cx);
        let rows = self.shown.rows.clone().unwrap_or_default();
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

    fn diff(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = self.shown.file.clone() else {
            return widgets::empty_state(
                IconName::File,
                "Pick a file",
                "Choose a file on the left to see its diff.",
                p,
            );
        };
        let file = self.shown.chosen().cloned();
        let viewed = file.as_ref().and_then(|f| self.viewed(f, cx));
        let (group, path) = self.shown.place(&path);
        let (group, path) = (group.cloned(), path.to_string());
        let header = h_flex()
            .h(px(32.))
            .px(sp::S4)
            .gap(sp::S4)
            .border_b_1()
            .border_color(p.hairline)
            .when_some(group, |s, group| {
                s.child(
                    div()
                        .flex_none()
                        .max_w(px(120.))
                        .truncate()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(group),
                )
            })
            .child(
                style::file_name(&path, p)
                    .id("review-path")
                    .flex_1()
                    .font_family(theme::mono(cx))
                    .text_size(theme::MONO)
                    .tooltip(widgets::wide_tip(path.clone())),
            )
            .when_some(file.clone(), |s, f| s.child(self.changes(&f, p)))
            .when_some(file.clone().zip(viewed), |s, (f, viewed)| {
                s.child(
                    Button::new("review-mark-viewed")
                        .label(if viewed { "Viewed" } else { "Mark viewed" })
                        .dense()
                        .when(viewed, |b| b.ghost())
                        .when(!viewed, |b| b.outline())
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_viewed(f.clone(), !viewed, cx))),
                )
            });
        let body: AnyElement = if self.shown.is_gone() {
            widgets::empty_state(
                IconName::File,
                "This file is not changed any more",
                "Its changes were taken back, or it has another name now. Choose another file in the list.",
                p,
            )
        } else if let Some(file) = file.as_ref().filter(|f| f.binary) {
            let (title, text) = match (&file.not_shown, self.not_shown.clone()) {
                (Some(why), _) => only_named(why),
                (None, Some(text)) => ("Not shown".into(), text),
                (None, None) => ("Binary file".into(), "Binary files are not shown.".into()),
            };
            widgets::empty_state(IconName::File, title, text, p)
        } else if let Some(rows) = self.shown.rows.clone() {
            if rows.is_empty() {
                let (title, text) = self.shown.instead.clone();
                widgets::empty_state(IconName::File, title, text, p)
            } else {
                let list = uniform_list(
                    "review-diff",
                    rows.len(),
                    cx.processor(|this, range: Range<usize>, _window, cx| this.render_diff_rows(range, cx)),
                )
                .track_scroll(&self.shown.diff_scroll)
                .size_full();
                div()
                    .id("review-diff-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .vertical_scrollbar(&self.shown.diff_scroll)
                    .into_any_element()
            }
        } else {
            match self.shown.error.clone() {
                Some(error) => widgets::empty_state(IconName::CircleAlert, "The diff did not load", error, p),
                None => v_flex()
                    .p(sp::S4)
                    .gap(sp::S3)
                    .children((0..10).map(|i| Skeleton::new().h(px(10.)).w(px(180. + 60. * (i % 4) as f32))))
                    .into_any_element(),
            }
        };
        v_flex().size_full().child(header).child(body).into_any_element()
    }

    /// The lines added and removed, or that the file is only named.
    fn changes(&self, file: &ReviewFile, p: &Palette) -> AnyElement {
        let named = if self.not_shown.is_some() || file.not_shown.is_some() {
            "not shown"
        } else {
            "binary"
        };
        h_flex()
            .flex_none()
            .gap(sp::S2)
            .text_size(theme::LABEL)
            .font_features(theme::tabular())
            .when(file.binary, |s| s.child(div().text_color(p.dim).child(named)))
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

    /// What stands in the place of the files while there are none; `None` when there are some.
    fn instead(&self, p: &Palette, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        if let Some(review) = &self.shown.review {
            let (title, text) = self.empty.clone();
            return review
                .files
                .is_empty()
                .then(|| widgets::empty_state(IconName::CircleCheck, title, text, p));
        }
        Some(match (&self.waiting, self.error.clone()) {
            (Some(draw), _) => draw(window, cx),
            (None, Some(why)) => widgets::empty_state(IconName::CircleAlert, "The changes did not load", why, p),
            (None, None) => Skeleton::new().h(px(240.)).w_full().into_any_element(),
        })
    }
}

/// The name of a group over its files, and how many there are: "web · 2 files".
fn group_head(part: &Part, p: &Palette) -> AnyElement {
    let count = match part.files.len() {
        0 => "no changes".to_string(),
        n => widgets::counted(n as i64, "file"),
    };
    h_flex()
        .w_full()
        .h(style::FILE_ROW)
        .px(sp::S4)
        .gap(sp::S2)
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(part.name.clone()),
        )
        .child(div().flex_none().child(format!("· {count}")))
        .into_any_element()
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

impl Render for DiffPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let header = self.header.clone().map(|draw| draw(window, cx));
        if let Some(instead) = self.instead(&p, window, cx) {
            return v_flex()
                .size_full()
                .gap(sp::S4)
                .children(header)
                .child(instead)
                .into_any_element();
        }
        let files_list = uniform_list(
            "review-files",
            self.shown.entries.len(),
            cx.processor(|this, range: Range<usize>, _window, cx| this.render_file_rows(range, cx)),
        )
        .track_scroll(&self.shown.files_scroll)
        .size_full();
        let files = widgets::pane(&p).flex_none().child(
            div()
                .id("review-files-scroll")
                .relative()
                .size_full()
                .py(sp::S2)
                .child(files_list)
                .vertical_scrollbar(&self.shown.files_scroll),
        );
        let stale = self.error.is_some();
        let old_lines = !stale && self.shown.live && self.shown.rows.is_some() && self.shown.error.is_some();
        let diff = widgets::pane(&p)
            .child(self.diff(&p, cx))
            .when(old_lines, |s| s.opacity(0.8));
        if self.stacked {
            // Live the list keeps its height: the lines under it are read while files come and go.
            let rows = if self.shown.live {
                6
            } else {
                self.shown.entries.len().clamp(1, 6)
            } as f32;
            return div()
                .id("review-page")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .w_full()
                        .gap(sp::S4)
                        .children(header)
                        .child(files.w_full().h(style::FILE_ROW * rows + sp::S5))
                        .child(diff.w_full().flex_none().h(px(360.)))
                        .when(stale, |s| s.opacity(0.8)),
                )
                .into_any_element();
        }
        v_flex()
            .size_full()
            .gap(sp::S4)
            .children(header)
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
#[path = "diff_pane_tests.rs"]
mod tests;

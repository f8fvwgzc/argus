//! Folders page: the folders in the graph (add, browse, re-index, remove) and the graphs on disk
//! (delete, prune, prune-days setting), with what they add up to on top.
//!
//! The requests are those of the web page's Folders panel (`.notes/map_web-ui.md` §4.5,
//! `crates/argus-proxy/src/ui.html` `#p_folders`): `POST repos {"path"}`, `DELETE repos?path=`,
//! `GET browse?path=`, `DELETE graphs?dir=`, `POST graphs/prune {"days"}`,
//! `POST settings {"prune_graphs_days"}`.
//!
//! Both tables name the folder first, with its path as a quiet second line; what a folder has
//! to say in whole sentences (searches that would read too much) stands under the table. The
//! page's single `#msg` line becomes toasts, its `confirm()` an `AlertDialog`, and buttons show
//! a spinner while their request runs. The folder picker drops answers that arrive after a newer
//! Browse. Rows are rebuilt only when the status snapshot changes.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::{Value, json};

use crate::api::models::{
    AddedRepo, Browse, DeletedGraph, GraphDir, GraphsReport, PrunedGraphs, RemovedRepo, Repo, SettingsPatch, Status,
};
use crate::api::{self, ApiError};
use crate::log::info;
use crate::state::{AppState, STATUS_EVERY};
use crate::theme::{self, Palette};
use crate::ui::cache::{self, mixed_text, note};
use crate::ui::projects::style::{base_name, tilde};
use crate::ui::rules::content_width;
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, middle};
use crate::ui::widgets::{self, DotState, Tone, counted, js_round, mb, n, nn, size, to_fixed};

/// Placeholder of the path input.
pub const PATH_PLACEHOLDER: &str = "/path/to/a/repository";
/// Empty text of the folders table.
pub const NO_FOLDER: &str = "No folder yet. Add one above, or start Codex in a git repository.";
/// Empty text of the graphs table.
pub const NO_GRAPH: &str = "No graph on disk.";
/// Empty text of the folder picker.
pub const NO_SUBFOLDERS: &str = "No folders here.";
/// Add and index with an empty path.
pub const PICK_FIRST: &str = "Type or pick a folder first.";
/// Toast after Re-index.
pub const REINDEXING: &str = "Re-indexing …";
/// The picker's first row when the folder has a parent (`‹` is U+2039).
pub const UP: &str = "\u{2039} up";
/// Text before the prune-days input.
pub const PRUNE_LABEL: &str = "Delete unused graphs every day, after";
/// Help after the prune-days input, verbatim.
pub const PRUNE_HELP: &str = "0 = never. Unused: not a listed folder, and not written for that many days or its folder \
                              is gone. A graph also holds the facts learned in its folder.";
/// The page's `confirm()` before deleting one graph, verbatim.
pub const DELETE_GRAPH_CONFIRM: &str = "Delete this graph and the facts learned in it? This cannot be undone.";
/// A graph whose folder was not recorded, and why.
pub const UNKNOWN_ROOT: [&str; 2] = ["Unknown folder", "built before Argus recorded it"];
/// Help under the name of the "Graphs on disk" card; what it counts comes before it.
pub const GRAPHS_HELP: &str = "Removing a folder from the list keeps its graph, and the facts learned in it; delete \
                               one here only when you no longer need it. Deleting cannot be undone. Sizes are read \
                               once a minute.";
/// Title of the sentences about folders that searches would read.
pub const BULKY_TITLE: &str = "Searches would read more than your code";

/// After this long, a snapshot that still shows a watched folder as it was is taken as the
/// answer (it was requested after the folder was sent: the poll runs every 3 s).
const WATCH_GRACE: Duration = Duration::from_secs(2 * STATUS_EVERY.as_secs());
/// The page shows at most this many bulky-folder warnings per folder.
const BULKY_SHOWN: usize = 5;

/// Height of a row: a name and a quiet second line.
const FOLDER_ROW: Pixels = px(48.);
/// What the page has over and under a table: the header, the numbers, the head of a card.
const ABOVE_TABLES: f32 = 330.;
/// Widest the path input gets with its two buttons.
const ADD_WIDTH: Pixels = px(640.);
/// Height and least width of a folder in the picker, and the lines of them it shows at first.
const PICK_HEIGHT: Pixels = px(28.);
const PICK_WIDTH: f32 = 220.;
const PICK_LINES: usize = 6;
/// What the picker takes from the card's width: borders, the card's padding and its own.
const PICK_CHROME: f32 = 44.;

// ------------------------------------------------------------------------------------------
// Rows and texts (pure, unit-tested)
// ------------------------------------------------------------------------------------------

/// The word and the dot of a folder's state.
pub fn repo_state(state: &str) -> (SharedString, DotState) {
    match state {
        "ready" => ("Ready".into(), DotState::Up),
        "indexing" => ("Indexing".into(), DotState::Working),
        "failed" => ("Failed".into(), DotState::Down),
        "missing" => ("Missing".into(), DotState::NeedsYou),
        other => (other.to_string().into(), DotState::NeedsYou),
    }
}

/// One number over the tables: its label, the number, and a quiet note.
type Number = (&'static str, String, String);

/// How many folders are in which state: "all ready", "3 ready, 1 indexing".
fn states_note(repos: &[Repo]) -> String {
    if repos.is_empty() {
        return "none yet".into();
    }
    if repos.iter().all(|r| r.state == "ready") {
        return "all ready".into();
    }
    ["ready", "indexing", "failed", "missing"]
        .into_iter()
        .map(|state| (repos.iter().filter(|r| r.state == state).count(), state))
        .filter(|(count, _)| *count > 0)
        .map(|(count, state)| format!("{} {state}", n(count)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The numbers over the tables. The daemon counts only the folders that are ready, so without
/// one of those the counts are unknown.
fn numbers(s: &Status) -> [Number; 5] {
    let ready: Vec<&Repo> = s.repos.iter().filter(|r| r.state == "ready").collect();
    let total = |count: fn(&Repo) -> i64| {
        let known = s.repos.is_empty() || !ready.is_empty();
        nn(known.then(|| ready.iter().map(|r| count(r)).sum::<i64>()))
    };
    let files_note = if ready.len() == s.repos.len() {
        "read into the graph"
    } else {
        "in the ready folders"
    };
    let graphs = &s.graphs;
    let graphs_note = match graphs.graphs.len() {
        0 => "none yet".to_string(),
        all if graphs.unlisted == 0 => format!("{}, all listed", counted(all, "graph")),
        all => format!("{}, {} not listed", counted(all, "graph"), n(graphs.unlisted)),
    };
    [
        ("Folders", n(s.repos.len()), states_note(&s.repos)),
        ("Files", total(|r| r.files), files_note.into()),
        ("Symbols", total(|r| r.symbols), "found in these files".into()),
        ("Facts", total(|r| r.memories), "learned in these folders".into()),
        ("Graphs on disk", size(graphs.total_bytes), graphs_note),
    ]
}

/// One line of mixed text: `(text, is_mono)` pieces.
pub type Line = Vec<(String, bool)>;

/// Up to five "Searches would read …" sentences, then "and N more folders like these".
pub fn bulky_lines(r: &Repo) -> Vec<Line> {
    let mut lines: Vec<Line> = r
        .bulky
        .iter()
        .take(BULKY_SHOWN)
        .map(|d| {
            let file = if d.ignore_file.is_empty() {
                format!("{}/.gitignore", r.root)
            } else {
                d.ignore_file.clone()
            };
            let files = counted(d.files, "file");
            vec![
                ("Searches would read ".to_string(), false),
                (format!("{}/", d.path), true),
                (format!(" ({}, {files}): {}. Add ", size(d.bytes), d.reason), false),
                (d.ignore_line.clone(), true),
                (" to ".to_string(), false),
                (tilde(&file), true),
            ]
        })
        .collect();
    if r.bulky.len() > BULKY_SHOWN {
        let more = counted(r.bulky.len() - BULKY_SHOWN, "more folder");
        lines.push(vec![(format!("and {more} like these"), false)]);
    }
    lines
}

/// What a folder has to say about searches: its name and its [`bulky_lines`].
type BulkyFolder = (SharedString, Vec<Line>);

/// The folders with something that searches would read, in server order.
fn bulky_folders(s: &Status) -> Vec<BulkyFolder> {
    s.repos
        .iter()
        .filter(|r| !r.bulky.is_empty())
        .map(|r| (r.name.clone().into(), bulky_lines(r)))
        .collect()
}

/// One row of the folders table, formatted.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoRow {
    /// Canonical path; sent verbatim to `POST repos` and `DELETE repos`.
    pub root: SharedString,
    pub name: SharedString,
    /// The path as it is shown, with `~` for the home folder.
    pub path: SharedString,
    pub state: SharedString,
    pub dot: DotState,
    /// Under the state: why it failed, how long the last index took.
    pub detail: Option<SharedString>,
    /// Counts are known once a folder is ready.
    pub files: SharedString,
    pub symbols: SharedString,
    pub facts: SharedString,
}

/// The folders table, in server order.
pub fn repo_rows(s: &Status) -> Vec<RepoRow> {
    s.repos
        .iter()
        .map(|r| {
            let (state, dot) = repo_state(&r.state);
            let count = |count: i64| SharedString::from(nn((r.state == "ready" || count > 0).then_some(count)));
            let detail: Vec<String> = (!r.detail.is_empty())
                .then(|| r.detail.clone())
                .into_iter()
                .chain(
                    r.index_seconds
                        .map(|secs| format!("last index {} s", to_fixed(secs, 1))),
                )
                .collect();
            RepoRow {
                root: r.root.clone().into(),
                name: r.name.clone().into(),
                path: tilde(&r.root).into(),
                state,
                dot,
                detail: (!detail.is_empty()).then(|| detail.join(" · ").into()),
                files: count(r.files),
                symbols: count(r.symbols),
                facts: count(r.memories),
            }
        })
        .collect()
}

/// One row of the graphs table, formatted.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphRow {
    /// Graph folder name; sent to `DELETE graphs?dir=`.
    pub dir: SharedString,
    /// The whole path of the graph folder.
    pub path: SharedString,
    /// The folder it was built for; `None` shows [`UNKNOWN_ROOT`].
    pub root: Option<SharedString>,
    /// The name of that folder, and its path as it is shown.
    pub name: SharedString,
    pub place: SharedString,
    pub size: SharedString,
    pub state: SharedString,
    pub dot: DotState,
    /// Under the state: why the graph is not needed any more.
    pub detail: Option<SharedString>,
    /// Listed graphs have no Delete button.
    pub listed: bool,
}

/// The graphs table, in server order (sorted by folder name).
pub fn graph_rows(gr: &GraphsReport) -> Vec<GraphRow> {
    gr.graphs
        .iter()
        .map(|g| {
            let (state, dot, detail) = if g.listed {
                ("Listed", DotState::Up, None)
            } else if g.exists == Some(false) {
                ("Not listed", DotState::NeedsYou, Some("folder no longer exists".into()))
            } else {
                ("Not listed", DotState::Idle, None)
            };
            let root = g.root.as_deref().filter(|r| !r.is_empty());
            let (name, place) = match root {
                Some(root) => (base_name(root).to_string(), tilde(root)),
                None => (UNKNOWN_ROOT[0].into(), UNKNOWN_ROOT[1].into()),
            };
            GraphRow {
                dir: g.dir.clone().into(),
                path: g.path.clone().into(),
                root: root.map(|r| r.to_string().into()),
                name: name.into(),
                place: place.into(),
                size: mb(g.bytes).into(),
                state: state.into(),
                dot,
                detail,
                listed: g.listed,
            }
        })
        .collect()
}

/// The words under the name of the "Graphs on disk" card.
pub fn graphs_note(gr: &GraphsReport) -> String {
    let size = mb(gr.unlisted_bytes);
    match gr.unlisted {
        0 => GRAPHS_HELP.into(),
        1 => format!("1 graph ({size}) belongs to a folder that is not in the list. {GRAPHS_HELP}"),
        more => format!(
            "{} graphs ({size}) belong to folders that are not in the list. {GRAPHS_HELP}",
            n(more)
        ),
    }
}

/// Toast after Add and index.
pub fn indexing_message(root: &str) -> String {
    format!("Indexing {root} \u{2026}")
}

/// Toast after Remove; `graph` is the folder's graph from the last snapshot.
pub fn removed_message(graph: Option<&GraphDir>) -> String {
    let graph = graph
        .map(|g| format!(" ({} MB, {})", to_fixed(g.bytes as f64 / 1_048_576.0, 1), g.path))
        .unwrap_or_default();
    format!(
        "Removed from the list. Its graph{graph} stays on disk; delete it under Graphs on disk when you no longer \
         need it."
    )
}

/// Toast after deleting one graph.
pub fn deleted_message(r: &DeletedGraph) -> String {
    format!(
        "Deleted {} ({} MB).",
        r.deleted,
        to_fixed(r.bytes as f64 / 1_048_576.0, 1)
    )
}

/// Toast after Delete unused now.
pub fn pruned_message(r: &PrunedGraphs) -> String {
    format!(
        "Deleted {}, {} MB.",
        counted(r.deleted.len(), "graph"),
        to_fixed(r.bytes as f64 / 1_048_576.0, 0)
    )
}

/// Toast after saving the prune days.
pub fn saved_days_message(days: i64) -> String {
    if days != 0 {
        format!("Unused graphs are deleted every day after {}.", counted(days, "day"))
    } else {
        "Unused graphs are kept.".into()
    }
}

/// The question before Delete unused now.
pub fn prune_confirm(days: i64) -> String {
    format!(
        "Delete every graph that is not a listed folder and was not used for {} (or whose folder is gone)? The \
         facts learned in them go too. This cannot be undone.",
        counted(days, "day")
    )
}

/// The note once a watched folder is no longer indexing.
pub fn indexed_message(r: &Repo) -> (String, Tone) {
    if r.state == "ready" {
        (
            format!(
                "{} is indexed: {}, {}.",
                r.name,
                counted(r.files, "file"),
                counted(r.symbols, "symbol")
            ),
            Tone::Ok,
        )
    } else {
        let detail = if r.detail.is_empty() {
            String::new()
        } else {
            format!(" ({})", r.detail)
        };
        (format!("{}: {}{detail}", r.name, r.state), Tone::Bad)
    }
}

/// JS `Number(text)` for what an `<input type="number">` can hold: trimmed, empty is 0,
/// `Infinity`, `0x`/`0o`/`0b` integers and decimal literals; anything else is NaN.
pub fn js_number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return f64::NAN;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = lower.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |v| v as f64);
        }
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// `x || fallback` for a number: NaN and 0 take the fallback.
fn or_number(x: f64, fallback: f64) -> f64 {
    if x.is_nan() || x == 0.0 { fallback } else { x }
}

/// Save: `Math.max(0, Math.round(Number(value) || 0))`.
pub fn save_days_value(text: &str) -> i64 {
    js_round(or_number(js_number(text), 0.0)).max(0.0) as i64
}

/// Delete unused now: `Math.max(1, Math.round(Number(value) || 14))`.
pub fn prune_days_value(text: &str) -> i64 {
    js_round(or_number(js_number(text), 14.0)).max(1.0) as i64
}

/// One row of the folder picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseEntry {
    pub label: SharedString,
    pub path: SharedString,
    pub git: bool,
}

/// The picker's rows: `‹ up` when the folder has a parent, then its sub-folders.
pub fn browse_entries(b: &Browse) -> Vec<BrowseEntry> {
    let up = b.parent.as_ref().filter(|p| !p.is_empty()).map(|parent| BrowseEntry {
        label: UP.into(),
        path: parent.clone().into(),
        git: false,
    });
    up.into_iter()
        .chain(b.folders.iter().map(|f| BrowseEntry {
            label: f.name.clone().into(),
            path: f.path.clone().into(),
            git: f.git,
        }))
        .collect()
}

/// Body of `POST repos` (Add and index, Re-index): `{"path": …}`.
pub fn repo_body(path: &str) -> Value {
    json!({ "path": path })
}

/// Body of `POST graphs/prune` (Delete unused now): `{"days": n}`.
pub fn prune_body(days: i64) -> Value {
    json!({ "days": days })
}

/// Body of `POST settings` for Save: `{"prune_graphs_days": n}` and nothing else.
pub fn prune_days_patch(days: i64) -> SettingsPatch {
    SettingsPatch {
        prune_graphs_days: Some(days),
        ..Default::default()
    }
}

/// The text the page shows for a failed request: the daemon's `error`, else what went wrong.
pub fn error_text(error: &ApiError) -> String {
    match error {
        ApiError::Status { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// A toast in the page's message classes: ok, bad, warn, dim.
pub fn notification(text: impl Into<SharedString>, tone: Tone) -> Notification {
    let text = text.into();
    match tone {
        Tone::Ok => Notification::success(text),
        Tone::Bad => Notification::error(text),
        Tone::Warn => Notification::warning(text),
        Tone::Dim | Tone::Neutral => Notification::info(text),
    }
}

fn toast(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, tone: Tone) {
    window.push_notification(notification(text, tone), cx);
}

// ------------------------------------------------------------------------------------------
// The indexing watch (`watch(root)` / `pending` of the page)
// ------------------------------------------------------------------------------------------

/// What a folder looked like, to tell a fresh answer from one requested before the POST.
#[derive(Debug, Clone, PartialEq)]
struct RepoMark {
    state: String,
    detail: String,
    files: i64,
    symbols: i64,
    index_seconds: Option<f64>,
}

impl RepoMark {
    fn of(r: &Repo) -> Self {
        Self {
            state: r.state.clone(),
            detail: r.detail.clone(),
            files: r.files,
            symbols: r.symbols,
            index_seconds: r.index_seconds,
        }
    }
}

/// A folder sent for indexing whose result the tab will report once.
#[derive(Debug, Clone)]
struct Pending {
    root: String,
    since: Instant,
    /// The folder in the snapshot shown when it was sent (`None`: not listed yet).
    before: Option<RepoMark>,
    seen_indexing: bool,
}

/// What a snapshot means for the watch.
#[derive(Debug, Clone, PartialEq)]
enum Watch {
    Wait,
    /// The folder is gone from the list: stop silently, like the page.
    Drop,
    Report(String, Tone),
}

impl Pending {
    /// The page reads the result "only from a status requested after the folder was sent". A
    /// poll can be in flight while the POST runs, so a snapshot that arrived after `since` but
    /// still shows the folder exactly as before is not trusted until [`WATCH_GRACE`] passed.
    fn check(&mut self, s: &Status, arrived: Option<Instant>, now: Instant) -> Watch {
        if !arrived.is_some_and(|at| at > self.since) {
            return Watch::Wait;
        }
        let settled = now.saturating_duration_since(self.since) >= WATCH_GRACE;
        match s.repos.iter().find(|r| r.root == self.root) {
            None if self.before.is_some() || settled => Watch::Drop,
            None => Watch::Wait,
            Some(r) if r.state == "indexing" => {
                self.seen_indexing = true;
                Watch::Wait
            }
            Some(r) => {
                if self.seen_indexing || settled || self.before.as_ref() != Some(&RepoMark::of(r)) {
                    let (text, tone) = indexed_message(r);
                    Watch::Report(text, tone)
                } else {
                    Watch::Wait
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// A folder: its name over its path. The path is cut in the middle, so that its end stays
/// readable; `full` is in the tooltip.
fn folder_cell(
    id: impl Into<ElementId>,
    name: SharedString,
    path: SharedString,
    full: SharedString,
    known: bool,
    cx: &App,
) -> AnyElement {
    let p = theme::palette(cx);
    middle(
        v_flex()
            .id(id)
            .w_full()
            .min_w_0()
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .when(known, |el| el.font_weight(FontWeight::MEDIUM))
                    .when(!known, |el| el.text_color(p.dim))
                    .child(name),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(theme::LABEL)
                    .when(known, |el| el.font_family(theme::mono(cx)))
                    .text_color(p.dim)
                    .child(path),
            ),
    )
}

/// A state: a dot and a word, over a quiet line that says more (all of it in the tooltip).
fn state_cell(
    id: (&'static str, usize),
    dot: DotState,
    word: SharedString,
    detail: Option<SharedString>,
    p: &Palette,
) -> AnyElement {
    let tip = detail.clone();
    middle(
        v_flex()
            .id(id)
            .w_full()
            .min_w_0()
            .when_some(tip, |el, tip| {
                el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::ICON_GAP)
                    .child(widgets::state_dot("state-dot", dot, p))
                    .child(div().min_w_0().truncate().child(word)),
            )
            .children(detail.map(|detail| {
                div()
                    .w_full()
                    .truncate()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(detail)
            })),
    )
}

/// The buttons at the end of a row.
fn actions_cell(buttons: impl IntoIterator<Item = Button>) -> AnyElement {
    middle(h_flex().w_full().justify_end().gap(theme::ICON_GAP).children(buttons))
}

/// What a button of a folder's row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RepoAction {
    Reindex,
    Remove,
}

/// Delegate of the "Folders in the graph" table.
pub struct ReposTable {
    rows: Vec<RepoRow>,
    /// Folders whose request is in flight.
    busy: HashSet<(RepoAction, SharedString)>,
    view: WeakEntity<FoldersView>,
    fit: Fit,
}

impl ReposTable {
    fn button(&self, action: RepoAction, row_ix: usize, root: &SharedString) -> Button {
        let (id, label) = match action {
            RepoAction::Reindex => ("reindex", "Re-index"),
            RepoAction::Remove => ("remove", "Remove"),
        };
        let busy = self.busy.contains(&(action, root.clone()));
        let (view, root) = (self.view.clone(), root.clone());
        Button::new((id, row_ix))
            .label(label)
            .xsmall()
            .outline()
            .loading(busy)
            .disabled(busy)
            .on_click(move |_, window, cx| {
                view.update(cx, |this, cx| match action {
                    RepoAction::Reindex => this.reindex(root.clone(), window, cx),
                    RepoAction::Remove => this.remove(root.clone(), window, cx),
                })
                .ok();
            })
    }
}

impl Fitted for ReposTable {
    const COLS: &'static [Col] = &[
        Col::text("folder", "Folder", 178., 3.),
        Col::text("state", "State", 134., 1.),
        Col::number("files", "Files", 76.),
        Col::number("symbols", "Symbols", 84.),
        Col::number("facts", "Facts", 60.),
        Col::text("actions", "", 150., 0.),
    ];

    fn fit(&self) -> &Fit {
        &self.fit
    }

    fn fit_mut(&mut self) -> &mut Fit {
        &mut self.fit
    }

    fn total(&self) -> usize {
        self.rows.len()
    }
}

impl TableDelegate for ReposTable {
    fn columns_count(&self, _: &App) -> usize {
        Self::COLS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.fit.rows(self.rows.len())
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        sheet::column::<Self>(&self.fit, col_ix)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        match col_ix {
            0 => folder_cell(
                ("repo-folder", row_ix),
                row.name.clone(),
                row.path.clone(),
                row.root.clone(),
                true,
                cx,
            ),
            1 => state_cell(
                ("repo-state", row_ix),
                row.dot,
                row.state.clone(),
                row.detail.clone(),
                &theme::palette(cx),
            ),
            2 => middle(cache::num_cell(row.files.clone())),
            3 => middle(cache::num_cell(row.symbols.clone())),
            4 => middle(cache::num_cell(row.facts.clone())),
            _ => actions_cell([
                self.button(RepoAction::Reindex, row_ix, &row.root),
                self.button(RepoAction::Remove, row_ix, &row.root),
            ]),
        }
    }

    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => format!("{}, {}", row.name, row.root).into(),
            1 => match &row.detail {
                Some(detail) => format!("{}, {detail}", row.state).into(),
                None => row.state.clone(),
            },
            2 => row.files.clone(),
            3 => row.symbols.clone(),
            4 => row.facts.clone(),
            _ => "Re-index, Remove".into(),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(NO_FOLDER.into(), &theme::palette(cx))
    }
}

/// Delegate of the "Graphs on disk" table.
pub struct GraphsTable {
    rows: Vec<GraphRow>,
    /// Graph folders whose DELETE is in flight.
    deleting: HashSet<SharedString>,
    view: WeakEntity<FoldersView>,
    fit: Fit,
}

impl Fitted for GraphsTable {
    const COLS: &'static [Col] = &[
        Col::text("folder", "Built for", 200., 3.),
        Col::text("graph", "Graph folder", 140., 2.),
        Col::number("size", "Size", 76.),
        Col::text("state", "State", 150., 1.),
        Col::text("action", "", 76., 0.),
    ];

    fn fit(&self) -> &Fit {
        &self.fit
    }

    fn fit_mut(&mut self) -> &mut Fit {
        &mut self.fit
    }

    fn total(&self) -> usize {
        self.rows.len()
    }
}

impl TableDelegate for GraphsTable {
    fn columns_count(&self, _: &App) -> usize {
        Self::COLS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.fit.rows(self.rows.len())
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        sheet::column::<Self>(&self.fit, col_ix)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        match col_ix {
            0 => folder_cell(
                ("graph-folder", row_ix),
                row.name.clone(),
                row.place.clone(),
                row.root.clone().unwrap_or_else(|| row.place.clone()),
                row.root.is_some(),
                cx,
            ),
            1 => {
                let tip = row.path.clone();
                middle(
                    div()
                        .id(("graph-dir", row_ix))
                        .w_full()
                        .truncate()
                        .text_ellipsis_middle()
                        .font_family(theme::mono(cx))
                        .text_size(theme::MONO)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(row.dir.clone()),
                )
            }
            2 => middle(cache::num_cell(row.size.clone())),
            3 => state_cell(
                ("graph-state", row_ix),
                row.dot,
                row.state.clone(),
                row.detail.clone(),
                &theme::palette(cx),
            ),
            _ if row.listed => div().into_any_element(),
            _ => {
                let busy = self.deleting.contains(&row.dir);
                let view = self.view.clone();
                let (dir, path) = (row.dir.clone(), row.path.clone());
                actions_cell([Button::new(("delete-graph", row_ix))
                    .label("Delete")
                    .xsmall()
                    .outline()
                    .loading(busy)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.confirm_delete_graph(dir.clone(), path.clone(), window, cx)
                        })
                        .ok();
                    })])
            }
        }
    }

    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => format!("{}, {}", row.name, row.root.as_ref().unwrap_or(&row.place)).into(),
            1 => row.path.clone(),
            2 => row.size.clone(),
            3 => match &row.detail {
                Some(detail) => format!("{}, {detail}", row.state).into(),
                None => row.state.clone(),
            },
            _ if row.listed => SharedString::default(),
            _ => "Delete".into(),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(NO_GRAPH.into(), &theme::palette(cx))
    }
}

// ------------------------------------------------------------------------------------------
// The view
// ------------------------------------------------------------------------------------------

/// The folder picker: the folders in the one whose path is in the input.
struct Picker {
    entries: Vec<BrowseEntry>,
    /// The user asked for every folder.
    all: bool,
}

/// Folders view.
pub struct FoldersView {
    state: Entity<AppState>,
    /// The snapshot the rows were built from.
    seen: Option<Arc<Status>>,
    /// The numbers on top; `None` before the first snapshot.
    numbers: Option<[Number; 5]>,
    repos: Entity<TableState<ReposTable>>,
    bulky: Vec<BulkyFolder>,
    graphs: Entity<TableState<GraphsTable>>,
    graphs_note: SharedString,
    path_input: Entity<InputState>,
    days_input: Entity<InputState>,
    /// The folder picker; `None` while hidden.
    picker: Option<Picker>,
    /// Number of the latest Browse; older answers are dropped.
    browse_seq: u64,
    browsing: bool,
    pending: Option<Pending>,
    adding: bool,
    saving_days: bool,
    pruning: bool,
    /// Row counts last logged (folders, graphs).
    logged: Option<(usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl FoldersView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let repos = cx.new(|cx| {
            let table = ReposTable {
                rows: Vec::new(),
                busy: HashSet::new(),
                view: view.clone(),
                fit: Fit::default(),
            };
            cache::read_only_table(table, window, cx)
        });
        let graphs = cx.new(|cx| {
            let table = GraphsTable {
                rows: Vec::new(),
                deleting: HashSet::new(),
                view,
                fit: Fit::default(),
            };
            cache::read_only_table(table, window, cx)
        });
        let path_input = cx.new(|cx| InputState::new(window, cx).placeholder(PATH_PLACEHOLDER));
        let days_input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![cx.observe_in(&state, window, |this: &mut Self, _, window, cx| this.sync(window, cx))];
        let mut this = Self {
            state,
            seen: None,
            numbers: None,
            repos,
            bulky: Vec::new(),
            graphs,
            graphs_note: SharedString::default(),
            path_input,
            days_input,
            picker: None,
            browse_seq: 0,
            browsing: false,
            pending: None,
            adding: false,
            saving_days: false,
            pruning: false,
            logged: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Applies a status notification: the indexing watch, then (on a new snapshot) the numbers,
    /// the rows and the prune-days input.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (status, arrived) = {
            let state = self.state.read(cx);
            (state.status.clone(), state.status_at)
        };
        let Some(status) = status else { return };
        if let Some(pending) = self.pending.as_mut() {
            match pending.check(&status, arrived, Instant::now()) {
                Watch::Wait => {}
                Watch::Drop => self.pending = None,
                Watch::Report(text, tone) => {
                    self.pending = None;
                    toast(window, cx, text, tone);
                }
            }
        }
        if self.seen.as_ref().is_some_and(|seen| Arc::ptr_eq(seen, &status)) {
            return;
        }
        self.seen = Some(status.clone());

        let numbers = numbers(&status);
        let bulky = bulky_folders(&status);
        let note = SharedString::from(graphs_note(&status.graphs));
        let mut changed = false;
        if self.numbers.as_ref() != Some(&numbers) || self.bulky != bulky || self.graphs_note != note {
            self.numbers = Some(numbers);
            self.bulky = bulky;
            self.graphs_note = note;
            changed = true;
        }
        let repos = repo_rows(&status);
        let counts = (repos.len(), status.graphs.graphs.len());
        self.repos.update(cx, |table, cx| {
            if table.delegate().rows != repos {
                table.delegate_mut().rows = repos;
                cx.notify();
                changed = true;
            }
        });
        let graphs = graph_rows(&status.graphs);
        self.graphs.update(cx, |table, cx| {
            if table.delegate().rows != graphs {
                table.delegate_mut().rows = graphs;
                cx.notify();
                changed = true;
            }
        });

        // The page refills the input on every answer unless it has the focus.
        let days = status.settings.prune_graphs_days.to_string();
        let focused = self.days_input.read(cx).focus_handle(cx).is_focused(window);
        if !focused && self.days_input.read(cx).value() != days.as_str() {
            self.days_input
                .update(cx, |input, cx| input.set_value(days, window, cx));
        }

        if self.logged != Some(counts) {
            self.logged = Some(counts);
            info!(
                "folders tab: {} folders ({} ready), {} graphs on disk ({} unlisted)",
                counts.0,
                status.repos.iter().filter(|r| r.state == "ready").count(),
                counts.1,
                status.graphs.unlisted
            );
        }
        // The cards are as tall as their rows, so the page is drawn again with them.
        if changed {
            cx.notify();
        }
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.refresh(cx));
    }

    /// Shows a button of a folder's row as busy or not. False when it was so already.
    fn set_busy(&self, action: RepoAction, root: &SharedString, busy: bool, cx: &mut Context<Self>) -> bool {
        self.repos.update(cx, |table, cx| {
            let key = (action, root.clone());
            let all = &mut table.delegate_mut().busy;
            let changed = if busy { all.insert(key) } else { all.remove(&key) };
            if changed {
                cx.notify();
            }
            changed
        })
    }

    /// `watch(root)`: report the folder's indexing result once it is known.
    fn watch(&mut self, root: String, cx: &App) {
        let before = self
            .state
            .read(cx)
            .status
            .as_ref()
            .and_then(|s| s.repos.iter().find(|r| r.root == root).map(RepoMark::of));
        self.pending = Some(Pending {
            root,
            since: Instant::now(),
            before,
            seen_indexing: false,
        });
    }

    /// Add and index: `POST repos {"path": …}`.
    fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            toast(window, cx, PICK_FIRST, Tone::Warn);
            return;
        }
        if self.adding {
            return;
        }
        self.adding = true;
        cx.notify();
        let body = repo_body(&path);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<AddedRepo>(api::REPOS, &body));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.adding = false;
                match result {
                    Ok(added) => {
                        toast(window, cx, indexing_message(&added.root), Tone::Ok);
                        this.watch(added.root, cx);
                        this.path_input.update(cx, |input, cx| input.set_value("", window, cx));
                        this.picker = None;
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.pending = None;
                        toast(window, cx, error_text(&error), Tone::Bad);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Browse: `GET browse?path=…`, then show the picker.
    fn browse(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_seq += 1;
        let seq = self.browse_seq;
        self.browsing = true;
        cx.notify();
        let target = api::browse_path(&path);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.get::<Browse>(&target));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                if seq != this.browse_seq {
                    return;
                }
                this.browsing = false;
                match result {
                    Ok(listing) => {
                        this.picker = Some(Picker {
                            entries: browse_entries(&listing),
                            all: false,
                        });
                        if !listing.path.is_empty() {
                            let shown = listing.path.clone();
                            this.path_input
                                .update(cx, |input, cx| input.set_value(shown, window, cx));
                        }
                        if let Some(error) = listing.error.filter(|e| !e.is_empty()) {
                            this.pending = None;
                            toast(window, cx, error, Tone::Bad);
                        } else if let Some(note) = listing.note.filter(|n| !n.is_empty()) {
                            this.pending = None;
                            toast(window, cx, note, Tone::Warn);
                        }
                    }
                    Err(error) => {
                        this.pending = None;
                        toast(window, cx, error_text(&error), Tone::Bad);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Re-index: `POST repos {"path": root}`.
    fn reindex(&mut self, root: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if !self.set_busy(RepoAction::Reindex, &root, true, cx) {
            return;
        }
        let body = repo_body(&root);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<AddedRepo>(api::REPOS, &body));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.set_busy(RepoAction::Reindex, &root, false, cx);
                match result {
                    Ok(_) => {
                        this.watch(root.to_string(), cx);
                        toast(window, cx, REINDEXING, Tone::Ok);
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.pending = None;
                        toast(window, cx, error_text(&error), Tone::Bad);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Remove (no confirmation, like the page: the graph stays on disk): `DELETE repos?path=`.
    fn remove(&mut self, root: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if !self.set_busy(RepoAction::Remove, &root, true, cx) {
            return;
        }
        self.pending = None;
        let graph = self.state.read(cx).status.as_ref().and_then(|s| {
            s.graphs
                .graphs
                .iter()
                .find(|g| g.root.as_deref() == Some(root.as_ref()))
                .cloned()
        });
        let target = api::remove_repo_path(&root);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.delete::<RemovedRepo>(&target));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.set_busy(RepoAction::Remove, &root, false, cx);
                match result {
                    Ok(_) => {
                        toast(window, cx, removed_message(graph.as_ref()), Tone::Dim);
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.pending = None;
                        toast(window, cx, error_text(&error), Tone::Bad);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks before deleting one unlisted graph.
    fn confirm_delete_graph(
        &mut self,
        dir: SharedString,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        let mono = theme::mono(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let dir = dir.clone();
            alert
                .title("Delete graph")
                .description(DELETE_GRAPH_CONFIRM)
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(theme::MONO)
                        .child(path.clone()),
                )
                .show_cancel(true)
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.delete_graph(dir.clone(), window, cx))
                        .ok();
                    true
                })
        });
    }

    /// Delete: `DELETE graphs?dir=…`.
    fn delete_graph(&mut self, dir: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let started = self.graphs.update(cx, |table, cx| {
            let inserted = table.delegate_mut().deleting.insert(dir.clone());
            cx.notify();
            inserted
        });
        if !started {
            return;
        }
        let target = api::delete_graph_path(&dir);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.delete::<DeletedGraph>(&target));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.graphs.update(cx, |table, cx| {
                    table.delegate_mut().deleting.remove(&dir);
                    cx.notify();
                });
                match result {
                    Ok(deleted) => {
                        toast(window, cx, deleted_message(&deleted), Tone::Ok);
                        this.refresh(cx);
                    }
                    Err(error) => toast(window, cx, error_text(&error), Tone::Bad),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Save: `POST settings {"prune_graphs_days": v}`.
    fn save_days(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving_days {
            return;
        }
        let days = save_days_value(&self.days_input.read(cx).value());
        self.saving_days = true;
        cx.notify();
        let patch = prune_days_patch(days);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Value>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.saving_days = false;
                match result {
                    Ok(_) => {
                        toast(window, cx, saved_days_message(days), Tone::Dim);
                        this.refresh(cx);
                    }
                    Err(error) => toast(window, cx, error_text(&error), Tone::Bad),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks before Delete unused now.
    fn confirm_prune(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pruning {
            return;
        }
        let days = prune_days_value(&self.days_input.read(cx).value());
        let view = cx.weak_entity();
        let text = SharedString::from(prune_confirm(days));
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            alert
                .title("Delete unused graphs")
                .description(text.clone())
                .show_cancel(true)
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.prune(days, window, cx)).ok();
                    true
                })
        });
    }

    /// Delete unused now: `POST graphs/prune {"days": n}`.
    fn prune(&mut self, days: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.pruning {
            return;
        }
        self.pruning = true;
        cx.notify();
        let body = prune_body(days);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<PrunedGraphs>(api::PRUNE_GRAPHS, &body));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.pruning = false;
                match result {
                    Ok(pruned) => {
                        toast(window, cx, pruned_message(&pruned), Tone::Dim);
                        this.refresh(cx);
                    }
                    Err(error) => toast(window, cx, error_text(&error), Tone::Bad),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // -------------------------------------------------------------------- elements

    /// The path input with Browse and Add, at the right of the card's name.
    fn add_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_grow(3.)
            .flex_basis(px(0.))
            .min_w_0()
            .max_w(ADD_WIDTH)
            .gap(theme::SM)
            .child(div().flex_1().min_w_0().child(Input::new(&self.path_input).small()))
            .child(
                Button::new("folders-browse")
                    .label("Browse")
                    .small()
                    .outline()
                    .loading(self.browsing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let path = this.path_input.read(cx).value().trim().to_string();
                        this.browse(path, window, cx)
                    })),
            )
            .child(
                Button::new("folders-add")
                    .label("Add and index")
                    .primary()
                    .small()
                    .loading(self.adding)
                    .disabled(self.adding)
                    .on_click(cx.listener(|this, _, window, cx| this.add_repo(window, cx))),
            )
            .into_any_element()
    }

    /// The folder picker in a card `card` px wide: the folders side by side, the first lines of
    /// them until all are asked for.
    fn picker(&self, picker: &Picker, card: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (columns, width) = pick_columns(card);
        let count = picker.entries.len();
        let shown = if picker.all {
            count
        } else {
            count.min(columns * PICK_LINES)
        };
        let hover = p.hover;
        let folders = picker.entries.iter().take(shown).enumerate().map(|(ix, entry)| {
            let (path, tip) = (entry.path.clone(), entry.path.clone());
            h_flex()
                .id(("folder-pick", ix))
                .flex_none()
                .w(px(width))
                .h(PICK_HEIGHT)
                .px(theme::SM)
                .gap(theme::ICON_GAP)
                .rounded(theme::RADIUS_ROW)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.browse(path.to_string(), window, cx)))
                .when(entry.label.as_ref() != UP, |el| {
                    el.child(Icon::new(IconName::Folder).size(theme::CAPTION).text_color(p.dim))
                })
                .child(div().min_w_0().truncate().child(entry.label.clone()))
                .when(entry.git, |el| {
                    el.child(div().flex_none().text_size(theme::LABEL).text_color(p.dim).child("git"))
                })
        });
        let more = (count > columns * PICK_LINES).then(|| {
            let words = if picker.all {
                "Show fewer".to_string()
            } else {
                format!("Show all {}", n(count))
            };
            Button::new("folder-picker-all")
                .label(words)
                .ghost()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(picker) = this.picker.as_mut() {
                        picker.all = !picker.all;
                        cx.notify();
                    }
                }))
        });
        let close = Button::new("folder-picker-close")
            .label("Close")
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, _, cx| {
                // An answer that is still on its way does not open it again.
                this.browse_seq += 1;
                this.browsing = false;
                this.picker = None;
                cx.notify();
            }));
        v_flex()
            .w_full()
            .flex_none()
            .px(theme::LG)
            .pb(theme::MD)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .p(theme::XS)
                    .rounded(theme::RADIUS_ROW)
                    .border_1()
                    .border_color(p.hairline)
                    .children(folders)
                    .when(count == 0, |el| {
                        el.child(div().px(theme::SM).py(theme::XS).text_color(p.dim).child(NO_SUBFOLDERS))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .pt(theme::XS)
                    .gap(theme::SM)
                    .children(more)
                    .child(close),
            )
            .into_any_element()
    }

    /// The sentences about folders that searches would read, under the table.
    fn bulky(&self, p: &Palette, mono: &SharedString) -> Option<AnyElement> {
        if self.bulky.is_empty() {
            return None;
        }
        let folders = self.bulky.iter().map(|(name, lines)| {
            v_flex()
                .w_full()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.clone()),
                )
                .children(lines.iter().map(|parts| {
                    div()
                        .w_full()
                        .text_color(p.dim)
                        .child(mixed_text(parts.iter().map(|(text, mono)| (text, *mono)), mono))
                }))
        });
        Some(
            v_flex()
                .w_full()
                .flex_none()
                .gap(theme::SM)
                .px(theme::LG)
                .py(theme::MD)
                .border_t_1()
                .border_color(p.hairline)
                .text_size(theme::CAPTION)
                .child(
                    h_flex()
                        .w_full()
                        .gap(theme::ICON_GAP)
                        .text_color(p.warn)
                        .child(Icon::new(IconName::TriangleAlert).size(theme::CAPTION).flex_none())
                        .child(div().flex_1().min_w_0().child(BULKY_TITLE)),
                )
                .children(folders)
                .into_any_element(),
        )
    }

    fn folders_card(&self, card: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let add = self.add_bar(cx);
        let picker = self.picker.as_ref().map(|picker| self.picker(picker, card, p, cx));
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Folders in the graph", Some(add), p))
            .children(picker)
            .child(sheet::table_box("folders-all", &self.repos, FOLDER_ROW, cx))
            .children(self.bulky(p, &theme::mono(cx)))
            .into_any_element()
    }

    /// The daily cleanup: after how many days, and the button that does it now.
    fn prune_bar(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let days = h_flex()
            .flex_wrap()
            .min_w_0()
            .gap(theme::ICON_GAP)
            .child(div().flex_none().child(PRUNE_LABEL))
            .child(div().flex_none().w(px(90.)).child(Input::new(&self.days_input).small()))
            .child(div().flex_none().child("days"))
            .child(
                Button::new("graphs-prune-save")
                    .label("Save")
                    .small()
                    .outline()
                    .loading(self.saving_days)
                    .disabled(self.saving_days)
                    .on_click(cx.listener(|this, _, window, cx| this.save_days(window, cx))),
            );
        let now = Button::new("graphs-prune")
            .label("Delete unused now")
            .small()
            .outline()
            .loading(self.pruning)
            .disabled(self.pruning)
            .on_click(cx.listener(|this, _, window, cx| this.confirm_prune(window, cx)));
        v_flex()
            .w_full()
            .flex_none()
            .gap(theme::ICON_GAP)
            .px(theme::LG)
            .py(theme::MD)
            .border_t_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(theme::MD)
                    .child(days)
                    .child(div().flex_none().child(now)),
            )
            .child(
                div()
                    .w_full()
                    .max_w(theme::READING_WIDTH)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(PRUNE_HELP),
            )
            .into_any_element()
    }

    fn graphs_card(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let prune = self.prune_bar(p, cx);
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Graphs on disk", None, p))
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .max_w(theme::READING_WIDTH)
                    .child(note(self.graphs_note.clone(), p)),
            )
            .child(sheet::table_box("folders-graphs-all", &self.graphs, FOLDER_ROW, cx))
            .child(prune)
            .into_any_element()
    }
}

/// Folders next to each other in the picker of a card `card` px wide, and the width of one.
fn pick_columns(card: f32) -> (usize, f32) {
    let width = (card - PICK_CHROME).max(PICK_WIDTH);
    let columns = (width / PICK_WIDTH).floor();
    (columns as usize, (width / columns).floor())
}

impl Render for FoldersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(numbers) = self.numbers.clone() else {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus lists the folders in the graph as soon as the proxy answers.",
                &p,
            );
        };
        let card = content_width(window, cx);
        let most = sheet::rows_that_fit(window, FOLDER_ROW, ABOVE_TABLES);
        sheet::fit(&self.repos, card, most, cx);
        sheet::fit(&self.graphs, card, most, cx);
        let facts = numbers
            .into_iter()
            .map(|(label, value, note)| Fact::new(label, value).note(note))
            .collect();
        sheet::sheet(
            "folders-page",
            [
                sheet::facts(facts, &p),
                self.folders_card(card, &p, cx),
                self.graphs_card(&p, cx),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::{BrowseFolder, Bulky};
    use crate::ui::prompts::check_columns;

    fn repo(state: &str) -> Repo {
        Repo {
            root: "/w/app".into(),
            name: "app".into(),
            state: state.into(),
            files: 1_234,
            symbols: 56_789,
            memories: 3,
            ..Default::default()
        }
    }

    fn bulky(i: usize) -> Bulky {
        Bulky {
            path: format!("web/dist{i}"),
            bytes: 3_565_158,
            files: 1_200,
            reason: "built files".into(),
            ignore_line: format!("/web/dist{i}/"),
            ignore_file: String::new(),
        }
    }

    fn joined(line: &Line) -> String {
        line.iter().map(|(text, _)| text.as_str()).collect()
    }

    #[test]
    fn repo_rows_say_what_is_known() {
        let mut ready = repo("ready");
        ready.index_seconds = Some(12.25);
        let mut failed = repo("failed");
        failed.detail = "boom".into();
        failed.index_seconds = Some(1.);
        let mut indexing = repo("indexing");
        (indexing.files, indexing.symbols, indexing.memories) = (0, 0, 0);
        let mut empty = indexing.clone();
        empty.state = "ready".into();
        let status = Status {
            repos: vec![ready, failed, indexing, repo("missing"), empty],
            ..Default::default()
        };
        let rows = repo_rows(&status);
        assert_eq!((rows[0].state.as_ref(), rows[0].dot), ("Ready", DotState::Up));
        assert_eq!(rows[0].detail.as_deref(), Some("last index 12.3 s"));
        assert_eq!(rows[0].path, "/w/app");
        assert_eq!(rows[0].files, "1,234");
        assert_eq!(rows[0].symbols, "56,789");
        assert_eq!(rows[0].facts, "3");
        assert_eq!((rows[1].state.as_ref(), rows[1].dot), ("Failed", DotState::Down));
        assert_eq!(rows[1].detail.as_deref(), Some("boom · last index 1.0 s"));
        assert_eq!((rows[2].state.as_ref(), rows[2].dot), ("Indexing", DotState::Working));
        assert_eq!(rows[2].detail, None);
        assert_eq!(rows[2].files, widgets::UNKNOWN, "not counted yet");
        assert_eq!((rows[3].state.as_ref(), rows[3].dot), ("Missing", DotState::NeedsYou));
        assert_eq!(rows[4].files, "0", "counted, and none found");
    }

    #[test]
    fn numbers_add_up_the_ready_folders() {
        let mut status = Status {
            repos: vec![repo("ready"), repo("ready")],
            graphs: GraphsReport {
                graphs: vec![GraphDir::default(); 3],
                total_bytes: 187_768_350,
                unlisted: 1,
                unlisted_bytes: 5_333_115,
            },
            ..Default::default()
        };
        let values = |s: &Status| numbers(s).map(|(_, value, _)| value);
        let notes = |s: &Status| numbers(s).map(|(_, _, note)| note);
        assert_eq!(values(&status), ["2", "2,468", "113,578", "6", "179 MB"]);
        assert_eq!(notes(&status)[0], "all ready");
        assert_eq!(notes(&status)[4], "3 graphs, 1 not listed");
        let mut indexing = repo("indexing");
        indexing.files = 0;
        status.repos.push(indexing.clone());
        assert_eq!(values(&status)[1], "2,468");
        assert_eq!(notes(&status)[0], "2 ready, 1 indexing");
        assert_eq!(notes(&status)[1], "in the ready folders");
        // Only a folder that is still read: its counts are unknown, not 0.
        status.repos = vec![indexing];
        assert_eq!(values(&status)[..4], ["1", "–", "–", "–"]);
        let none = Status::default();
        assert_eq!(values(&none), ["0", "0", "0", "0", "0 B"]);
        assert_eq!(
            (notes(&none)[0].as_str(), notes(&none)[4].as_str()),
            ("none yet", "none yet")
        );
    }

    #[test]
    fn columns_take_the_width_and_keep_their_names_on_one_line() {
        check_columns(ReposTable::COLS, 700.);
        check_columns(GraphsTable::COLS, 700.);
    }

    #[test]
    fn the_picker_fills_the_card() {
        assert_eq!(pick_columns(700.), (2, 328.));
        assert_eq!(pick_columns(1600.), (7, 222.));
        assert_eq!(pick_columns(100.), (1, PICK_WIDTH));
    }

    #[test]
    fn bulky_warnings_stop_at_five() {
        let mut r = repo("ready");
        r.bulky = (0..7).map(bulky).collect();
        r.bulky[1].ignore_file = "/w/app/.ignore".into();
        let lines = bulky_lines(&r);
        assert_eq!(lines.len(), 6);
        assert_eq!(
            joined(&lines[0]),
            "Searches would read web/dist0/ (3.4 MB, 1,200 files): built files. Add /web/dist0/ to /w/app/.gitignore"
        );
        assert!(joined(&lines[1]).ends_with(" to /w/app/.ignore"));
        assert_eq!(joined(&lines[5]), "and 2 more folders like these");
        let mono: Vec<&str> = lines[0].iter().filter(|(_, m)| *m).map(|(t, _)| t.as_str()).collect();
        assert_eq!(mono, ["web/dist0/", "/web/dist0/", "/w/app/.gitignore"]);
        r.bulky.truncate(5);
        assert_eq!(bulky_lines(&r).len(), 5);
        let status = status_with(vec![repo("ready"), r]);
        assert_eq!(bulky_folders(&status).len(), 1, "a folder without any says nothing");
    }

    #[test]
    fn graph_rows_name_the_folder_first() {
        let report = GraphsReport {
            graphs: vec![
                GraphDir {
                    dir: "app-1a2b3c4d".into(),
                    path: "/d/graphs/app-1a2b3c4d".into(),
                    root: Some("/w/app".into()),
                    bytes: 182_435_235,
                    listed: true,
                    exists: Some(true),
                },
                GraphDir {
                    dir: "old-00000000".into(),
                    path: "/d/graphs/old-00000000".into(),
                    root: Some("/w/old".into()),
                    bytes: 5_333_115,
                    listed: false,
                    exists: Some(false),
                },
                GraphDir {
                    dir: "x-11111111".into(),
                    path: "/d/graphs/x-11111111".into(),
                    root: None,
                    bytes: 0,
                    listed: false,
                    exists: None,
                },
            ],
            total_bytes: 187_768_350,
            unlisted: 2,
            unlisted_bytes: 5_333_115,
        };
        let rows = graph_rows(&report);
        assert_eq!((rows[0].state.as_ref(), rows[0].dot), ("Listed", DotState::Up));
        assert_eq!((rows[0].name.as_ref(), rows[0].place.as_ref()), ("app", "/w/app"));
        assert_eq!(rows[0].size, "174 MB");
        assert_eq!(
            (rows[1].state.as_ref(), rows[1].dot),
            ("Not listed", DotState::NeedsYou)
        );
        assert_eq!(rows[1].detail.as_deref(), Some("folder no longer exists"));
        assert_eq!(rows[1].size, "5.1 MB");
        assert_eq!((rows[2].state.as_ref(), rows[2].dot), ("Not listed", DotState::Idle));
        assert_eq!(rows[2].root, None);
        assert_eq!([rows[2].name.as_ref(), rows[2].place.as_ref()], UNKNOWN_ROOT);
        assert!(graphs_note(&report).starts_with("2 graphs (5.1 MB) belong to folders that are not in the list. "));
        assert!(graphs_note(&report).ends_with(GRAPHS_HELP));
        assert_eq!(graphs_note(&GraphsReport::default()), GRAPHS_HELP);
    }

    #[test]
    fn messages_match_the_page() {
        assert_eq!(indexing_message("/w/app"), "Indexing /w/app \u{2026}");
        let graph = GraphDir {
            path: "/d/graphs/app-1".into(),
            bytes: 5_333_115,
            ..Default::default()
        };
        assert_eq!(
            removed_message(Some(&graph)),
            "Removed from the list. Its graph (5.1 MB, /d/graphs/app-1) stays on disk; delete it under Graphs \
             on disk when you no longer need it."
        );
        assert_eq!(
            removed_message(None),
            "Removed from the list. Its graph stays on disk; delete it under Graphs on disk when you no longer need \
             it."
        );
        let deleted = DeletedGraph {
            deleted: "old-0".into(),
            bytes: 182_435_235,
        };
        assert_eq!(deleted_message(&deleted), "Deleted old-0 (174.0 MB).");
        let pruned = PrunedGraphs {
            deleted: vec!["a".into(), "b".into()],
            bytes: 5_333_115,
            days: 14,
        };
        assert_eq!(pruned_message(&pruned), "Deleted 2 graphs, 5 MB.");
        assert_eq!(
            saved_days_message(30),
            "Unused graphs are deleted every day after 30 days."
        );
        assert_eq!(saved_days_message(0), "Unused graphs are kept.");
        assert_eq!(
            prune_confirm(14),
            "Delete every graph that is not a listed folder and was not used for 14 days (or whose folder is gone)? \
             The facts learned in them go too. This cannot be undone."
        );
        assert_eq!(
            indexed_message(&repo("ready")),
            ("app is indexed: 1,234 files, 56,789 symbols.".to_string(), Tone::Ok)
        );
        let mut failed = repo("failed");
        assert_eq!(indexed_message(&failed).0, "app: failed");
        failed.detail = "no access".into();
        assert_eq!(
            indexed_message(&failed),
            ("app: failed (no access)".to_string(), Tone::Bad)
        );
    }

    #[test]
    fn day_inputs_parse_like_number_and_math_round() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number("  12 "), 12.0);
        assert_eq!(js_number("0x10"), 16.0);
        assert!(js_number("abc").is_nan());
        assert!(js_number("inf").is_nan());
        assert_eq!(js_number("1e1"), 10.0);
        assert_eq!(save_days_value(""), 0);
        assert_eq!(save_days_value("abc"), 0);
        assert_eq!(save_days_value("2.5"), 3);
        assert_eq!(save_days_value("-4"), 0);
        assert_eq!(save_days_value("30"), 30);
        assert_eq!(prune_days_value(""), 14);
        assert_eq!(prune_days_value("0"), 14);
        assert_eq!(prune_days_value("-3"), 1);
        assert_eq!(prune_days_value("0.4"), 1);
        assert_eq!(prune_days_value("7"), 7);
    }

    #[test]
    fn browse_rows_start_with_up() {
        let listing = Browse {
            path: "/w".into(),
            parent: Some("/".into()),
            folders: vec![
                BrowseFolder {
                    name: "app".into(),
                    path: "/w/app".into(),
                    git: true,
                },
                BrowseFolder {
                    name: "docs".into(),
                    path: "/w/docs".into(),
                    git: false,
                },
            ],
            note: None,
            error: None,
        };
        let rows = browse_entries(&listing);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "\u{2039} up");
        assert_eq!(rows[0].path, "/");
        assert!(rows[1].git && !rows[2].git);
        let root = Browse {
            parent: Some(String::new()),
            ..Default::default()
        };
        assert!(browse_entries(&root).is_empty());
    }

    #[test]
    fn errors_show_the_daemon_message_only() {
        let error = ApiError::Status {
            status: 400,
            message: "`path` is required".into(),
        };
        assert_eq!(error_text(&error), "`path` is required");
        assert_eq!(error_text(&ApiError::Unreachable("refused".into())), "refused");
    }

    #[test]
    fn requests_match_the_page() {
        assert_eq!(repo_body("/w/my app").to_string(), r#"{"path":"/w/my app"}"#);
        assert_eq!(prune_body(14).to_string(), r#"{"days":14}"#);
        assert_eq!(
            serde_json::to_string(&prune_days_patch(30)).unwrap(),
            r#"{"prune_graphs_days":30}"#
        );
        assert_eq!(api::remove_repo_path("/w/my app"), "repos?path=%2Fw%2Fmy%20app");
        assert_eq!(api::delete_graph_path("app-1a2b3c4d"), "graphs?dir=app-1a2b3c4d");
        assert_eq!(api::browse_path(""), "browse?path=");
    }

    /// Polls `status` until the folder is no longer indexing.
    fn wait_indexed(client: &api::Client, root: &str) -> Repo {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let status: Status = client.get(api::STATUS).expect("status");
            if let Some(repo) = status.repos.iter().find(|r| r.root == root && r.state != "indexing") {
                return repo.clone();
            }
            assert!(Instant::now() < deadline, "indexing did not finish in time");
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Every request of this tab against a real daemon, with the tab's own bodies and parsers.
    /// Opt-in, and never against the live daemon:
    /// `ARGUS_SANDBOX_DAEMON=http://127.0.0.1:8893 ARGUS_SANDBOX_FOLDER=<a throwaway folder>
    /// cargo test --lib sandbox_daemon_round_trip -- --ignored`.
    #[test]
    #[ignore = "needs a sandbox daemon: set ARGUS_SANDBOX_DAEMON and ARGUS_SANDBOX_FOLDER"]
    fn sandbox_daemon_round_trip() {
        let (Ok(address), Ok(folder)) = (
            std::env::var("ARGUS_SANDBOX_DAEMON"),
            std::env::var("ARGUS_SANDBOX_FOLDER"),
        ) else {
            eprintln!("skipped: ARGUS_SANDBOX_DAEMON and ARGUS_SANDBOX_FOLDER are not set");
            return;
        };
        let client = api::Client::new(&address).expect("a loopback address");
        assert!(!client.base().ends_with(":8787"), "refusing to change the live daemon");
        let folder = std::path::PathBuf::from(folder);
        let name = folder.file_name().unwrap().to_string_lossy().to_string();
        let parent = folder.parent().unwrap().to_string_lossy().to_string();

        // Browse: the parent lists the folder, with `‹ up` first.
        let listing: Browse = client.get(&api::browse_path(&parent)).expect("browse");
        assert_eq!(listing.error, None);
        let rows = browse_entries(&listing);
        assert_eq!(rows.first().map(|r| r.label.as_ref()), Some(UP));
        assert!(rows.iter().any(|r| r.label.as_ref() == name), "{name} not listed");
        let missing: Browse = client
            .get(&api::browse_path(&format!("{parent}/no-such-folder-here")))
            .expect("browse");
        assert!(missing.error.is_some() || missing.note.is_some());

        // Add and index, then the watch's message.
        let added: AddedRepo = client
            .post(api::REPOS, &repo_body(&folder.to_string_lossy()))
            .expect("add");
        let repo = wait_indexed(&client, &added.root);
        let (text, tone) = indexed_message(&repo);
        assert_eq!(tone, Tone::Ok, "{text}");
        let row = repo_rows(&Status {
            repos: vec![repo.clone()],
            ..Default::default()
        })
        .remove(0);
        assert!(row.detail.is_some_and(|detail| detail.contains("last index")));

        // Re-index is the same request with the listed root.
        let again: AddedRepo = client.post(api::REPOS, &repo_body(&added.root)).expect("re-index");
        assert_eq!(again.root, added.root);
        std::thread::sleep(Duration::from_millis(300));
        let repo = wait_indexed(&client, &added.root);

        // Save the prune days, read them back, then put 0 back.
        let _: Value = client.post(api::SETTINGS, &prune_days_patch(30)).expect("save days");
        let status: Status = client.get(api::STATUS).expect("status");
        assert_eq!(status.settings.prune_graphs_days, 30);
        let _: Value = client.post(api::SETTINGS, &prune_days_patch(0)).expect("save days");

        // `days: 0` is refused with the daemon's own message (the page never sends it).
        let refused = client
            .post::<PrunedGraphs>(api::PRUNE_GRAPHS, &prune_body(0))
            .expect_err("days 0 is refused");
        assert!(error_text(&refused).contains("days"), "{refused}");

        // Remove keeps the graph on disk, unlisted.
        let removed: RemovedRepo = client.delete(&api::remove_repo_path(&added.root)).expect("remove");
        assert!(removed.removed);
        // A prune resets the daemon's one-minute graph listing; a fresh graph is kept.
        let pruned: PrunedGraphs = client.post(api::PRUNE_GRAPHS, &prune_body(1)).expect("prune");
        assert!(!pruned.deleted.contains(&repo.graph_dir), "a fresh graph was pruned");
        let status: Status = client.get(api::STATUS).expect("status");
        let graph = graph_rows(&status.graphs)
            .into_iter()
            .find(|g| g.dir.as_ref() == repo.graph_dir)
            .expect("the graph stays on disk");
        assert!(!graph.listed);
        assert_eq!(graph.state, "Not listed");
        assert_eq!(graph.root.as_deref(), Some(added.root.as_str()));

        // Delete it.
        let deleted: DeletedGraph = client.delete(&api::delete_graph_path(&graph.dir)).expect("delete");
        assert_eq!(deleted.deleted, repo.graph_dir);
        assert!(deleted_message(&deleted).starts_with("Deleted "));
        let status: Status = client.get(api::STATUS).expect("status");
        assert!(!status.graphs.graphs.iter().any(|g| g.dir == repo.graph_dir));
    }

    fn status_with(repos: Vec<Repo>) -> Status {
        Status {
            repos,
            ..Default::default()
        }
    }

    #[test]
    fn the_watch_reports_once_the_folder_is_done() {
        let since = Instant::now();
        let later = since + Duration::from_millis(500);
        let mut pending = Pending {
            root: "/w/app".into(),
            since,
            before: None,
            seen_indexing: false,
        };
        // A snapshot from before the POST is never read.
        assert_eq!(
            pending.check(&status_with(vec![repo("ready")]), Some(since), later),
            Watch::Wait
        );
        // Not listed yet in a quick answer: wait; still not listed after the grace: drop.
        assert_eq!(pending.check(&status_with(Vec::new()), Some(later), later), Watch::Wait);
        assert_eq!(
            pending.check(&status_with(Vec::new()), Some(later), since + WATCH_GRACE),
            Watch::Drop
        );
        assert_eq!(
            pending.check(&status_with(vec![repo("indexing")]), Some(later), later),
            Watch::Wait
        );
        assert!(pending.seen_indexing);
        assert_eq!(
            pending.check(&status_with(vec![repo("ready")]), Some(later), later),
            Watch::Report("app is indexed: 1,234 files, 56,789 symbols.".into(), Tone::Ok)
        );
    }

    #[test]
    fn a_reindex_waits_for_a_changed_answer() {
        let since = Instant::now();
        let later = since + Duration::from_millis(500);
        let before = repo("ready");
        let mut pending = Pending {
            root: "/w/app".into(),
            since,
            before: Some(RepoMark::of(&before)),
            seen_indexing: false,
        };
        // Same as before, soon after: possibly a poll from before the POST.
        assert_eq!(
            pending.check(&status_with(vec![before.clone()]), Some(later), later),
            Watch::Wait
        );
        let mut after = before.clone();
        after.index_seconds = Some(1.5);
        assert!(matches!(
            pending.check(&status_with(vec![after]), Some(later), later),
            Watch::Report(_, Tone::Ok)
        ));
        // Unchanged but past the grace period: report it.
        assert!(matches!(
            pending.check(&status_with(vec![before]), Some(later), since + WATCH_GRACE),
            Watch::Report(_, Tone::Ok)
        ));
        // Removed meanwhile: drop silently.
        assert_eq!(pending.check(&status_with(Vec::new()), Some(later), later), Watch::Drop);
    }
}

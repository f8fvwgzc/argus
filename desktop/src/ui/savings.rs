//! Savings page: what broke the prompt cache, what Argus saves against held-out sessions, and the
//! compaction what-if.
//!
//! The numbers and the help texts are those of the web page's Savings tab
//! (`.notes/map_web-ui.md` §4.3, `#p_savings` in `crates/argus-proxy/src/ui.html`), laid out by
//! [`sheet`]:
//!
//! - **The numbers** on top are the page's five prompt-cache cards.
//! - **Holdout**: the share held out (`POST settings {"holdout_share": Number(value) || 0}` on
//!   Save or Enter; the field follows the daemon's value unless it has the focus), the seven
//!   medians of both arms with the 95% interval of their difference, and the arms' notes. While
//!   none of them is known, the card says when they appear instead.
//! - **Prompt cache breaks**: the help note and what changed at each break. Next to it, or under
//!   the holdout while that is short, the first requests of sessions that started with a history.
//! - **Sessions with a break or a cold restart**, over the whole width: their names are long.
//! - **What if Codex compacted sooner?**: the web page shows it under the Sessions table when
//!   there are long sessions; here it always has its own card, folded at first. Like the page it
//!   fetches `GET compact-whatif` (slow) the first time it is opened, keeps the answer, and
//!   retries on the next open after a failure.

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, Subscription, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::input::{InputEvent, InputState, NumberInput};
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};

use crate::api;
use crate::api::models::{
    CompactWhatIf, CopyTotals, Difference, Holdout, Monitor, Prefix, SessionRow, Settings, SettingsPatch, Status,
};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache::{self, num_cell, text_cell};
use crate::ui::rules::{ROW, TWO_LINES, content_width, error_text, number_over};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, Pair, middle};
use crate::ui::widgets::{self, UNKNOWN, counted, js_round, js_string, n, pct, task_name, to_fixed};

/// The holdout table's metrics, in the page's order: (metric id, label).
pub const METRICS: [(&str, &str); 7] = [
    ("input_tokens", "Input"),
    ("cached_input_tokens", "Cached input"),
    ("uncached_input_tokens", "Uncached input"),
    ("output_tokens", "Output"),
    ("reasoning_tokens", "Reasoning"),
    ("requests", "Requests"),
    ("removed_tokens_sent", "Kept out by Argus"),
];

/// Note of the "Holdout" card.
pub const HOLDOUT_NOTE: &str = "Share of new conversations held out: every rule in shadow, no pack added. The two arms \
                                measure what Argus saves without the prompt enhancer, which both have.";

/// Note of the "Prompt cache breaks" card.
pub const BREAKS_NOTE: &str = "A break caused by Argus is a bug: the bytes Argus sent for an earlier item changed. A \
                               client break is Codex changing its own history (a compaction, an edit). A cold restart \
                               is a response after more than 5 idle minutes that read less than half of the previous \
                               request from the cache.";

/// What the page has over and under the tables next to the holdout: the header, the numbers, the
/// words of a card.
const ABOVE_TABLES: f32 = 350.;
/// What the window shows besides the rows of the sessions, scrolled to them: the page's header,
/// the title of the card and its button.
const AROUND_SESSIONS: f32 = 240.;
/// A session of the what-if is at least this wide; as many stand in a row as fit.
const WHATIF_WIDTH: f32 = 420.;
/// What the holdout and the causes of cache breaks need next to each other.
const HALF: f32 = 482.;

// ------------------------------------------------------------------------------------------
// Data: what the page computes (pure, tested below)
// ------------------------------------------------------------------------------------------

/// One metric of the holdout table. An unknown value is an en dash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldoutLine {
    pub metric: SharedString,
    pub with_argus: SharedString,
    pub held_out: SharedString,
    pub difference: SharedString,
    /// The 95% interval of the difference, `-1,200 to -100`; empty without one.
    pub interval: SharedString,
}

/// What the holdout card shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HoldoutLines {
    /// Seven rows.
    pub rows: Vec<HoldoutLine>,
    /// No value of any row is known: the card shows `waiting` in their place.
    pub unknown: bool,
    /// What the rows are, for the note over them.
    pub reading: String,
    /// When numbers appear, a paragraph each.
    pub waiting: Vec<SharedString>,
    /// The foot (`#holdout_note`); empty when there is nothing to say.
    pub note: SharedString,
}

/// Builds the holdout table from the web page's numbers.
pub fn holdout_lines(h: &Holdout) -> HoldoutLines {
    let med = |m: &BTreeMap<String, f64>, k: &str| m.get(k).map_or_else(|| UNKNOWN.to_string(), |v| n(js_round(*v)));
    // Object.fromEntries: a later entry for the same metric wins.
    let diffs: BTreeMap<&str, &Difference> = h.differences.iter().map(|d| (d.metric.as_str(), d)).collect();
    let rows: Vec<HoldoutLine> = METRICS
        .iter()
        .map(|(k, label)| {
            let d = diffs.get(k);
            HoldoutLine {
                metric: SharedString::from(*label),
                with_argus: med(&h.proxy.medians, k).into(),
                held_out: med(&h.holdout.medians, k).into(),
                difference: d.map_or_else(|| UNKNOWN.into(), |d| n(js_round(d.difference)).into()),
                interval: d.map_or_else(SharedString::default, |d| {
                    format!("{} to {}", n(js_round(d.low)), n(js_round(d.high))).into()
                }),
            }
        })
        .collect();
    let unknown = rows.iter().all(|r| {
        [&r.with_argus, &r.held_out, &r.difference]
            .iter()
            .all(|v| v.as_ref() == UNKNOWN)
    });
    let mut reading = format!(
        "Medians of {} with Argus and {} held out.",
        counted(h.proxy.sessions, "session"),
        n(h.holdout.sessions)
    );
    if rows.iter().any(|r| !r.interval.is_empty()) {
        reading.push_str(" The small line under a difference is its 95% interval.");
    }
    let mut waiting = vec![
        "The medians of an arm appear with its first session, the difference once both arms have enough of them."
            .into(),
    ];
    if h.share == 0. {
        waiting.push(
            "The share is 0 now, so no conversation is held out and none is measured. Save a share above 0 to start."
                .into(),
        );
    }
    let note = [
        h.note
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|note| format!("{}: each arm needs 30 sessions of the last 30 days.", sentence(note))),
        h.left_out_note.as_deref().filter(|s| !s.is_empty()).map(|note| {
            format!("{note}. The arms measure the rules, the packs and, with router_apply on, the effort together.")
        }),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    HoldoutLines {
        rows,
        unknown,
        reading,
        waiting,
        note: note.into(),
    }
}

/// `text` with a capital at its start: the daemon's notes have none.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Colour of a monitor card's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardTone {
    Ok,
    Bad,
    Plain,
}

/// One of the five prompt-cache numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorCard {
    pub label: &'static str,
    pub value: SharedString,
    pub note: &'static str,
    pub tone: CardTone,
}

/// The page's `#monitor` cards: the numbers on top.
pub fn monitor_cards(m: &Monitor) -> Vec<MonitorCard> {
    let breaks = m.proxy_breaks();
    let plain = |label, value: i64, note| MonitorCard {
        label,
        value: n(value).into(),
        note,
        tone: CardTone::Plain,
    };
    vec![
        MonitorCard {
            label: "Argus breaks",
            value: n(breaks).into(),
            note: if breaks != 0 {
                "a bug, please report it"
            } else {
                "none, as it should be"
            },
            tone: if breaks != 0 { CardTone::Bad } else { CardTone::Ok },
        },
        plain("Client breaks", m.client_breaks, "by Codex itself"),
        plain("Cold restarts", m.cold_restarts, "after 5 idle minutes"),
        plain("Tokens not cached", m.cold_tokens, "after cold restarts"),
        plain("Sent again", m.raw_retries, "requests"),
    ]
}

/// A cause under the name it has now: a daemon from before the rename says `lge: ...`.
fn cause_name(cause: &str) -> String {
    match cause.strip_prefix("lge: ") {
        Some(what) => format!("argus: {what}"),
        None => cause.to_string(),
    }
}

/// The page's `#causes` table: what changed, breaks, input not cached in those requests. Breaks
/// counted before causes were recorded have none, and get a row that says so.
pub fn cause_lines(m: &Monitor) -> Vec<[SharedString; 3]> {
    let named: i64 = m.causes.iter().map(|c| c.breaks).sum();
    let unnamed = m.proxy_breaks() + m.client_breaks - named;
    m.causes
        .iter()
        .map(|c| {
            [
                cause_name(&c.cause).into(),
                n(c.breaks).into(),
                n(c.uncached_tokens).into(),
            ]
        })
        .chain((unnamed > 0).then(|| ["not recorded (before v0.0.21)".into(), n(unnamed).into(), "".into()]))
        .collect()
}

/// The page's `#copies` table: how the session started, sessions, input, share cached. A parent is
/// the session the history was copied from; one Argus had changed must be sent the same way again.
pub fn copy_lines(m: &Monitor) -> Vec<[SharedString; 4]> {
    let row = |label: &'static str, c: &CopyTotals| {
        (c.sessions != 0).then(|| {
            [
                label.into(),
                n(c.sessions).into(),
                n(c.input_tokens).into(),
                pct(c.cached_input_tokens, c.input_tokens).into(),
            ]
        })
    };
    [
        row("a copy, sent as its parent was", &m.copies.from_parent),
        row("no changed parent in memory", &m.copies.no_parent),
    ]
    .into_iter()
    .flatten()
    .collect()
}
/// One row of the sessions table. `session` is prompt text: never log it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakLine {
    pub session: SharedString,
    /// What changed: the bug, if the bytes Argus sent changed, then the three most frequent causes.
    pub changed: SharedString,
    /// Length of the bug's words at the start of `changed`, which are red; 0 without one.
    pub bug: usize,
    pub proxy_breaks: SharedString,
    pub client_breaks: SharedString,
    pub cold_restarts: SharedString,
}

/// The conversations with a break or a cold restart, in the daemon's order.
pub fn break_lines(prefix: &Prefix) -> Vec<BreakLine> {
    prefix
        .conversations
        .iter()
        .filter(|c| c.proxy_breaks() != 0 || c.client_breaks != 0 || c.cold_restarts != 0)
        .map(|c| {
            let task = task_name(&c.task);
            let breaks = c.proxy_breaks();
            let bug = (breaks != 0).then(|| {
                // The page prints the item index raw; a missing index shows as unknown.
                let item = c
                    .first_proxy_break_item()
                    .map_or_else(|| UNKNOWN.to_string(), |i| i.to_string());
                format!("Argus changed item {item}: a bug, please report it")
            });
            let mut causes: Vec<_> = c.causes.iter().collect();
            causes.sort_by_key(|(_, count)| std::cmp::Reverse(count.breaks));
            let top = causes
                .iter()
                .take(3)
                .map(|(cause, count)| format!("{} {}", cause_name(cause), n(count.breaks)));
            BreakLine {
                session: if task.is_empty() { c.id.clone() } else { task }.into(),
                bug: bug.as_ref().map_or(0, String::len),
                changed: bug.into_iter().chain(top).collect::<Vec<_>>().join(" \u{b7} ").into(),
                proxy_breaks: n(breaks).into(),
                client_breaks: n(c.client_breaks).into(),
                cold_restarts: n(c.cold_restarts).into(),
            }
        })
        .collect()
}

/// `Number(value) || 0` for the share field.
pub fn parse_share(text: &str) -> f64 {
    let text = text.trim();
    if text.is_empty() {
        return 0.0;
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// One long session of the what-if.
#[derive(Debug, Clone, PartialEq)]
pub struct WhatIfBlock {
    /// Bold: the stored session's task, or `session <first 8 chars>`. Prompt text: never log it.
    pub title: String,
    /// False adds the dim "(not matched to a stored session)".
    pub matched: bool,
    /// ` (N requests, limit L, source, confidence C)`.
    pub detail: String,
    /// One line per candidate limit.
    pub lines: Vec<String>,
    /// Dim: how far the model is from the measured totals.
    pub accuracy: String,
}

/// What the what-if body shows (`whatif_html` of the page).
#[derive(Debug, Clone, PartialEq)]
pub enum WhatIfBody {
    Empty(String),
    Blocks { blocks: Vec<WhatIfBlock>, footer: String },
}

/// The dim suffix of a session the daemon does not list.
pub const NOT_MATCHED: &str = " (not matched to a stored session)";

/// Builds the what-if body; `sessions` are the status's sessions, to name known ones.
pub fn whatif_body(w: &CompactWhatIf, sessions: &[SessionRow]) -> WhatIfBody {
    if w.sessions.is_empty() {
        return WhatIfBody::Empty(format!(
            "No long session in Codex's session files of the last {} days.",
            n(w.days)
        ));
    }
    let blocks = w
        .sessions
        .iter()
        .map(|a| {
            let known = sessions.iter().find(|x| x.id == a.session_id);
            let title = match known {
                Some(known) => task_name(&known.task),
                None => format!("session {}", a.session_id.chars().take(8).collect::<String>()),
            };
            let lines = a
                .candidates
                .iter()
                .filter(|c| c.limit.is_some() && !c.flags.iter().any(|f| f == "session limit"))
                .map(|c| {
                    let at = n(c.limit);
                    if c.thrash {
                        format!("At {at}: Codex would compact every few requests; no saving is shown.")
                    } else if let Some(delta) = c.delta_pct {
                        format!(
                            "At {at}: about {}% {} weighted input cost, {} more compactions, Codex works from a \
                             summary after each.",
                            to_fixed(delta.abs(), 0),
                            if delta <= 0.0 { "less" } else { "more" },
                            n(c.run.compactions - a.model_run.compactions)
                        )
                    } else {
                        format!("At {at}: no estimate.")
                    }
                })
                .collect();
            WhatIfBlock {
                title,
                matched: known.is_some(),
                detail: format!(
                    " ({} requests, limit {}, {}, confidence {})",
                    n(a.work_requests),
                    n(a.limit),
                    a.limit_source,
                    a.confidence
                ),
                lines,
                accuracy: format!(
                    "The model at the current limit is off by {}% from your measured totals.",
                    to_fixed(a.error_pct.cost, 1)
                ),
            }
        })
        .collect();
    let footer = format!(
        "{} Set model_auto_compact_token_limit in ~/.codex/config.toml yourself if you decide to: Argus never \
         writes that file.",
        w.caveats.join(" ")
    );
    WhatIfBody::Blocks {
        blocks,
        footer: footer.trim_start().to_string(),
    }
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// Delegate of the holdout table.
#[derive(Default)]
pub struct HoldoutTable {
    rows: Vec<HoldoutLine>,
    fit: Fit,
}

impl Fitted for HoldoutTable {
    const COLS: &'static [Col] = &[
        Col::text("metric", "Per session", 130., 1.),
        Col::number("with_argus", "With Argus", 96.),
        Col::number("held_out", "Held out", 90.),
        Col::number("difference", "Difference", 148.),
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

impl TableDelegate for HoldoutTable {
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
        middle(match col_ix {
            0 => text_cell(("holdout-metric", row_ix), row.metric.clone(), None),
            1 => num_cell(row.with_argus.clone()),
            2 => num_cell(row.held_out.clone()),
            _ => number_over(row.difference.clone(), row.interval.clone(), &theme::palette(cx)),
        })
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => row.metric.clone(),
            1 => row.with_argus.clone(),
            2 => row.held_out.clone(),
            _ if row.interval.is_empty() => row.difference.clone(),
            _ => format!("{}, {}", row.difference, row.interval).into(),
        })
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// A table of one column of words and some of numbers.
pub trait Counts: 'static {
    /// The cells of a row.
    type Row: AsRef<[SharedString]> + PartialEq + 'static;
    /// Names the cells.
    const ID: &'static str;
    const COLS: &'static [Col];
    /// The line it shows without a row.
    const EMPTY: &'static str;
}

/// What changed at the cache breaks.
pub struct Causes;

impl Counts for Causes {
    type Row = [SharedString; 3];
    const ID: &'static str = "cause";
    const COLS: &'static [Col] = &[
        Col::text("cause", "What changed", 200., 1.),
        Col::number("breaks", "Breaks", 68.),
        Col::number("uncached", "Tokens not cached", 148.),
    ];
    const EMPTY: &'static str = "No cache break.";
}

/// The first requests of sessions that started with a history.
pub struct Starts;

impl Counts for Starts {
    type Row = [SharedString; 4];
    const ID: &'static str = "start";
    const COLS: &'static [Col] = &[
        Col::text("start", "How they started", 200., 1.),
        Col::number("sessions", "Sessions", 80.),
        Col::number("input", "Input", 98.),
        Col::number("cached", "Cached", 68.),
    ];
    const EMPTY: &'static str = "No session started with a history.";
}

/// Delegate of a [`Counts`] table.
pub struct CountTable<K: Counts> {
    rows: Vec<K::Row>,
    fit: Fit,
    kind: PhantomData<K>,
}

impl<K: Counts> Default for CountTable<K> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            fit: Fit::default(),
            kind: PhantomData,
        }
    }
}

impl<K: Counts> Fitted for CountTable<K> {
    const COLS: &'static [Col] = K::COLS;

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

impl<K: Counts> TableDelegate for CountTable<K> {
    fn columns_count(&self, _: &App) -> usize {
        K::COLS.len()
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
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(text) = self.rows.get(row_ix).and_then(|row| row.as_ref().get(col_ix)).cloned() else {
            return div().into_any_element();
        };
        middle(match col_ix {
            0 => text_cell((K::ID, row_ix), text, None),
            _ => num_cell(text),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(K::EMPTY.into(), &theme::palette(cx))
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row_ix)?.as_ref().get(col_ix).cloned()
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// Delegate of the sessions table.
#[derive(Default)]
pub struct BreakTable {
    rows: Vec<BreakLine>,
    fit: Fit,
}

impl Fitted for BreakTable {
    /// Together no wider than the page in the smallest window.
    const COLS: &'static [Col] = &[
        Col::text("session", "Session", 170., 3.),
        Col::text("changed", "What changed", 134., 2.),
        Col::number("proxy_breaks", "Argus breaks", 110.),
        Col::number("client_breaks", "Client breaks", 118.),
        Col::number("cold_restarts", "Cold restarts", 118.),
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

impl TableDelegate for BreakTable {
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
        let p = theme::palette(cx);
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        middle(match col_ix {
            0 => text_cell(("break-session", row_ix), row.session.clone(), None),
            1 => changed_cell(row_ix, row, &p),
            2 => div()
                .w_full()
                .when(row.bug != 0, |cell| cell.text_color(p.bad))
                .child(num_cell(row.proxy_breaks.clone()))
                .into_any_element(),
            3 => num_cell(row.client_breaks.clone()),
            _ => num_cell(row.cold_restarts.clone()),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row("No cache break and no cold restart.".into(), &theme::palette(cx))
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => row.session.clone(),
            1 => row.changed.clone(),
            2 => row.proxy_breaks.clone(),
            3 => row.client_breaks.clone(),
            _ => row.cold_restarts.clone(),
        })
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// What changed in a session, on one line: a bug of Argus in red, then the causes.
fn changed_cell(row_ix: usize, row: &BreakLine, p: &Palette) -> AnyElement {
    let tip = row.changed.clone();
    let red = HighlightStyle {
        color: Some(p.bad),
        ..Default::default()
    };
    div()
        .id(("break-changed", row_ix))
        .w_full()
        .truncate()
        .text_color(p.dim)
        .when(!tip.is_empty(), |cell| {
            cell.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .child(StyledText::new(row.changed.clone()).with_highlights((row.bug != 0).then_some((0..row.bug, red))))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// The view
// ------------------------------------------------------------------------------------------

/// The what-if's load state.
#[derive(Debug, Clone)]
enum WhatIf {
    /// Never opened.
    Idle,
    Loading,
    Loaded(Arc<CompactWhatIf>),
    /// `Could not compute: …`; the next open (or Retry) fetches again.
    Failed(SharedString),
}

/// Savings view.
pub struct SavingsView {
    state: Entity<AppState>,
    share: Entity<InputState>,
    arms: Entity<TableState<HoldoutTable>>,
    causes: Entity<TableState<CountTable<Causes>>>,
    starts: Entity<TableState<CountTable<Starts>>>,
    breaks: Entity<TableState<BreakTable>>,
    /// The snapshot the rows were built from.
    shown: Option<Arc<Status>>,
    holdout: HoldoutLines,
    cards: Vec<MonitorCard>,
    saving: bool,
    whatif_open: bool,
    whatif: WhatIf,
    /// Counts last logged.
    logged: Option<(i64, i64, usize, usize, usize)>,
    _whatif_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SavingsView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let share = cx.new(|cx| InputState::new(window, cx).step(0.05).min(0.).max(1.));
        let arms = cx.new(|cx| cache::read_only_table(HoldoutTable::default(), window, cx));
        let causes = cx.new(|cx| cache::read_only_table(CountTable::default(), window, cx));
        let starts = cx.new(|cx| cache::read_only_table(CountTable::default(), window, cx));
        let breaks = cx.new(|cx| cache::read_only_table(BreakTable::default(), window, cx));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe_in(&share, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save_share(window, cx);
                }
            }),
        ];
        let mut this = Self {
            state,
            share,
            arms,
            causes,
            starts,
            breaks,
            shown: None,
            holdout: HoldoutLines::default(),
            cards: Vec::new(),
            saving: false,
            whatif_open: false,
            whatif: WhatIf::Idle,
            logged: None,
            _whatif_task: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Rebuilds the rows when the status snapshot changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.state.read(cx).status.clone();
        let same = match (&status, &self.shown) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.shown = status.clone();
        let Some(status) = status else {
            cx.notify();
            return;
        };
        self.holdout = holdout_lines(&status.holdout);
        self.cards = monitor_cards(&status.monitor);
        let rows = break_lines(&status.prefix);
        let counts = (
            status.holdout.proxy.sessions,
            status.holdout.holdout.sessions,
            status.holdout.differences.len(),
            rows.len(),
            status.prefix.conversations.len(),
        );
        if self.logged != Some(counts) {
            info!(
                "savings tab: holdout {} rows ({} / {} sessions, {} differences), {} cache numbers, {} break rows of \
                 {} conversations, share {}",
                self.holdout.rows.len(),
                counts.0,
                counts.1,
                counts.2,
                self.cards.len(),
                counts.3,
                counts.4,
                js_string(status.settings.holdout_share)
            );
            self.logged = Some(counts);
        }
        let arms = self.holdout.rows.clone();
        self.arms.update(cx, |table, cx| {
            if table.delegate().rows != arms {
                table.delegate_mut().rows = arms;
                cx.notify();
            }
        });
        set_counts(&self.causes, cause_lines(&status.monitor), cx);
        set_counts(&self.starts, copy_lines(&status.monitor), cx);
        self.breaks.update(cx, |table, cx| {
            if table.delegate().rows != rows {
                table.delegate_mut().rows = rows;
                cx.notify();
            }
        });
        // Like the page: the field shows the daemon's value unless the user is typing in it.
        let value = js_string(status.settings.holdout_share);
        let focused = self.share.read(cx).focus_handle(cx).is_focused(window);
        if !focused && !self.saving {
            self.share.update(cx, |input, cx| {
                if input.value().as_ref() != value.as_str() {
                    input.set_value(value, window, cx);
                }
            });
        }
        cx.notify();
    }

    /// `POST settings {"holdout_share": Number(value) || 0}`.
    fn save_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let value = parse_share(&self.share.read(cx).value());
        self.saving = true;
        cx.notify();
        let patch = SettingsPatch {
            holdout_share: Some(value),
            ..Default::default()
        };
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(saved) => {
                        // The daemon stores a value outside 0-1 as 0: say what it kept.
                        let kept = js_string(saved.holdout_share);
                        window.push_notification(Notification::success(format!("Share held out: {kept}.")), cx);
                        this.share.update(cx, |input, cx| input.set_value(kept, window, cx));
                    }
                    Err(error) => {
                        info!("saving the holdout share failed: {error:?}");
                        window.push_notification(
                            Notification::error(error_text(&error)).title("The share was not saved"),
                            cx,
                        );
                    }
                }
                this.state.update(cx, |s, cx| s.refresh(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_whatif(&mut self, cx: &mut Context<Self>) {
        self.whatif_open = !self.whatif_open;
        if self.whatif_open && matches!(self.whatif, WhatIf::Idle | WhatIf::Failed(_)) {
            self.load_whatif(cx);
        }
        cx.notify();
    }

    /// `GET compact-whatif` on the background executor (it reads 30 days of rollouts).
    fn load_whatif(&mut self, cx: &mut Context<Self>) {
        if matches!(self.whatif, WhatIf::Loading) {
            return;
        }
        self.whatif = WhatIf::Loading;
        cx.notify();
        let task = self
            .state
            .read(cx)
            .call(cx, |client| client.get_slow::<CompactWhatIf>(api::COMPACT_WHATIF));
        self._whatif_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.whatif = match result {
                    Ok(answer) => {
                        info!(
                            "what-if: {} long sessions, {} caveats, {} rollouts read",
                            answer.sessions.len(),
                            answer.caveats.len(),
                            answer.rollouts_read
                        );
                        WhatIf::Loaded(Arc::new(answer))
                    }
                    Err(error) => {
                        info!("what-if failed: {error:?}");
                        WhatIf::Failed(format!("Could not compute: {}", error_text(&error)).into())
                    }
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// The holdout's numbers, or when they appear.
    fn holdout_pane(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let saving = self.saving;
        let right = h_flex()
            .flex_none()
            .gap(theme::SM)
            .text_size(theme::CAPTION)
            .child(div().text_color(p.dim).child("Share held out"))
            .child(NumberInput::new(&self.share).xsmall().w(px(96.)))
            .child(
                Button::new("holdout-save")
                    .label("Save")
                    .xsmall()
                    .loading(saving)
                    .disabled(saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save_share(window, cx))),
            )
            .into_any_element();
        let HoldoutLines {
            unknown,
            reading,
            waiting,
            note,
            ..
        } = &self.holdout;
        let pane = widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Holdout", Some(right), p));
        if *unknown {
            let words = waiting.iter().chain((!note.is_empty()).then_some(note));
            return pane
                .child(cache::note(HOLDOUT_NOTE, p))
                .child(
                    v_flex()
                        .w_full()
                        .flex_none()
                        .px(theme::LG)
                        .pb(theme::LG)
                        .gap(theme::SM)
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child(
                            div()
                                .text_size(theme::MESSAGE)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.ink)
                                .child("No numbers yet"),
                        )
                        .children(words.map(|text| div().child(text.clone()))),
                )
                .into_any_element();
        }
        pane.child(cache::note(format!("{HOLDOUT_NOTE} {reading}"), p))
            .child(sheet::table_box("holdout-all", &self.arms, self.holdout_row(), cx))
            .when(!note.is_empty(), |pane| {
                pane.child(
                    div()
                        .flex_none()
                        .px(theme::LG)
                        .py(theme::MD)
                        .border_t_1()
                        .border_color(p.hairline)
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(note.clone()),
                )
            })
            .into_any_element()
    }

    /// Height of the holdout's rows: two lines once there is an interval.
    fn holdout_row(&self) -> gpui::Pixels {
        if self.holdout.rows.iter().any(|row| !row.interval.is_empty()) {
            TWO_LINES
        } else {
            ROW
        }
    }

    fn causes_pane(&self, p: &Palette, cx: &App) -> AnyElement {
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Prompt cache breaks", None, p))
            .child(cache::note(BREAKS_NOTE, p))
            .child(sheet::table_box("causes-all", &self.causes, ROW, cx))
            .into_any_element()
    }

    /// The sessions that started with a history, if there was one.
    fn starts_pane(&self, p: &Palette, cx: &App) -> Option<AnyElement> {
        if self.starts.read(cx).delegate().rows.is_empty() {
            return None;
        }
        let pane = widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Sessions that started with a history", None, p))
            .child(sheet::table_box("starts-all", &self.starts, ROW, cx));
        Some(pane.into_any_element())
    }

    fn breaks_pane(&self, p: &Palette, cx: &App) -> AnyElement {
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header(
                "Sessions with a break or a cold restart",
                None,
                p,
            ))
            .child(sheet::table_box("breaks-all", &self.breaks, ROW, cx))
            .into_any_element()
    }

    fn whatif_pane(&self, status: &Status, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let open = self.whatif_open;
        let loading = matches!(self.whatif, WhatIf::Loading);
        let header = sheet::fold(
            "whatif-toggle",
            open,
            "What if Codex compacted sooner?",
            "An estimate, read from Codex's own session files",
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_whatif(cx)))
        .when(loading, |header| header.child(Spinner::new().xsmall()));
        let pane = widgets::pane(p).w_full().flex_none().child(header);
        if !open {
            return pane.into_any_element();
        }
        let body: AnyElement = match &self.whatif {
            WhatIf::Idle => div().child("Open to load.").into_any_element(),
            WhatIf::Loading => div().child("Reading the session files \u{2026}").into_any_element(),
            WhatIf::Failed(text) => h_flex()
                .w_full()
                .gap(theme::MD)
                .child(div().min_w_0().child(text.clone()))
                .child(
                    Button::new("whatif-retry")
                        .label("Retry")
                        .xsmall()
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.load_whatif(cx))),
                )
                .into_any_element(),
            WhatIf::Loaded(answer) => whatif_element(&whatif_body(answer, &status.sessions), p),
        };
        pane.child(
            div()
                .w_full()
                .flex_none()
                .px(theme::LG)
                .py(theme::MD)
                .border_t_1()
                .border_color(p.hairline)
                .text_color(p.dim) // the page's `#whatif_body` is `.dim` as a whole
                .child(body),
        )
        .into_any_element()
    }
}

/// Hands a [`Counts`] table its rows, if they changed.
fn set_counts<K: Counts>(table: &Entity<TableState<CountTable<K>>>, rows: Vec<K::Row>, cx: &mut App) {
    table.update(cx, |table, cx| {
        if table.delegate().rows != rows {
            table.delegate_mut().rows = rows;
            cx.notify();
        }
    });
}

/// The what-if body as elements: the sessions next to each other as far as they fit.
fn whatif_element(body: &WhatIfBody, p: &Palette) -> AnyElement {
    match body {
        WhatIfBody::Empty(text) => div().child(text.clone()).into_any_element(),
        WhatIfBody::Blocks { blocks, footer } => v_flex()
            .w_full()
            .gap(theme::LG)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_start()
                    .gap(theme::LG)
                    .children(blocks.iter().map(|block| whatif_block(block, p))),
            )
            .child(div().max_w(theme::READING_WIDTH).child(footer.clone()))
            .into_any_element(),
    }
}

/// One long session: `<b>title</b> (detail)`, a line per limit, and how far the model is off.
fn whatif_block(block: &WhatIfBlock, p: &Palette) -> AnyElement {
    let mut text = block.title.clone();
    let bold = HighlightStyle {
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let title = HighlightStyle {
        color: Some(p.ink),
        ..bold
    };
    let mut highlights = vec![(0..text.len(), title)];
    if !block.matched {
        let start = text.len();
        text.push_str(NOT_MATCHED);
        highlights.push((start..text.len(), bold));
    }
    text.push_str(&block.detail);
    v_flex()
        .flex_grow(1.)
        .flex_shrink(1.)
        .flex_basis(px(WHATIF_WIDTH))
        .min_w_0()
        .max_w(theme::READING_WIDTH)
        .gap(theme::XS)
        .child(StyledText::new(text).with_highlights(highlights))
        .children(block.lines.iter().map(|line| div().child(line.clone())))
        .child(div().child(block.accuracy.clone()))
        .into_any_element()
}

/// Cards under each other: one half of a [`Pair`].
fn column(cards: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    v_flex().w_full().gap(theme::LG).children(cards).into_any_element()
}

impl Render for SavingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(status) = self.shown.clone() else {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus shows the savings as soon as the proxy answers.",
                &p,
            );
        };
        let pair = Pair::new(HALF, HALF, window, cx);
        let most = sheet::rows_that_fit(window, ROW, ABOVE_TABLES);
        sheet::fit(&self.arms, pair.first(), self.holdout.rows.len(), cx);
        sheet::fit(&self.causes, pair.second(), most, cx);
        sheet::fit(&self.starts, pair.first().min(pair.second()), most, cx);
        let most = sheet::rows_that_fit(window, ROW, AROUND_SESSIONS);
        sheet::fit(&self.breaks, content_width(window, cx), most, cx);

        let facts = self.cards.iter().map(|card| {
            let fact = Fact::new(card.label, card.value.clone()).note(card.note);
            match card.tone {
                CardTone::Ok => fact.color(p.success),
                CardTone::Bad => fact.color(p.bad),
                CardTone::Plain => fact,
            }
        });
        let facts = sheet::facts(facts.collect(), &p);
        let (mut left, mut right) = (vec![self.holdout_pane(&p, cx)], vec![self.causes_pane(&p, cx)]);
        // The holdout is the short card until it has numbers, then the tall one: the third card
        // goes where the room is.
        let third = self.starts_pane(&p, cx);
        let room = if self.holdout.unknown { &mut left } else { &mut right };
        room.extend(third);
        sheet::sheet(
            "savings-page",
            [
                facts,
                pair.show(column(left), column(right)),
                self.breaks_pane(&p, cx),
                self.whatif_pane(&status, &p, cx),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::{
        Arm, BreakCause, Candidate, CauseCount, Copies, ErrorPct, PrefixConversation, Run, WhatIfAnalysis,
    };
    use crate::ui::rules::tests::assert_fits;

    #[test]
    fn holdout_matches_the_page() {
        let h = Holdout {
            proxy: Arm {
                arm: "proxy".into(),
                sessions: 31,
                medians: BTreeMap::from([("input_tokens".to_string(), 1234.5), ("requests".to_string(), 12.4)]),
            },
            holdout: Arm {
                arm: "proxy-holdout".into(),
                sessions: 30,
                medians: BTreeMap::from([("input_tokens".to_string(), 2000.0)]),
            },
            differences: vec![Difference {
                metric: "input_tokens".into(),
                difference: -765.5,
                low: -1200.4,
                high: -100.5,
            }],
            note: None,
            left_out: 3,
            left_out_note: Some("3 sessions left out".into()),
            share: 0.1,
        };
        let lines = holdout_lines(&h);
        assert!(!lines.unknown);
        assert_eq!(
            lines.reading,
            "Medians of 31 sessions with Argus and 30 held out. The small line under a difference is its 95% interval."
        );
        assert_eq!(lines.rows.len(), 7);
        let line = |metric: &str, with_argus: &str, held_out: &str, difference: &str, interval: &str| HoldoutLine {
            metric: metric.to_string().into(),
            with_argus: with_argus.to_string().into(),
            held_out: held_out.to_string().into(),
            difference: difference.to_string().into(),
            interval: interval.to_string().into(),
        };
        // Math.round(1234.5) = 1235; Math.round(-765.5) = -765; Math.round(-100.5) = -100.
        assert_eq!(lines.rows[0], line("Input", "1,235", "2,000", "-765", "-1,200 to -100"));
        assert_eq!(lines.rows[5], line("Requests", "12", "\u{2013}", "\u{2013}", ""));
        assert_eq!(lines.rows[6].metric, "Kept out by Argus");
        assert_eq!(
            lines.note,
            "3 sessions left out. The arms measure the rules, the packs and, with router_apply on, the effort \
             together."
        );

        assert_eq!(holdout_lines(&Holdout::default()).note, "");
    }

    #[test]
    fn a_holdout_without_a_number_says_when_they_appear() {
        let mut h = Holdout {
            note: Some("not enough sessions".into()),
            ..Default::default()
        };
        let empty = holdout_lines(&h);
        assert!(empty.unknown);
        assert_eq!(
            empty.note,
            "Not enough sessions: each arm needs 30 sessions of the last 30 days."
        );
        assert_eq!(empty.waiting.len(), 2);
        assert!(empty.waiting[1].contains("The share is 0 now"));
        h.share = 0.1;
        assert_eq!(holdout_lines(&h).waiting.len(), 1, "sessions are being held out");
        // One median is enough to show the table, without words about intervals it does not have.
        h.proxy.sessions = 1;
        h.proxy.medians.insert("requests".into(), 4.);
        let one = holdout_lines(&h);
        assert!(!one.unknown);
        assert_eq!(one.reading, "Medians of 1 session with Argus and 0 held out.");
    }

    #[test]
    fn monitor_cards_flag_argus_breaks() {
        let cards = monitor_cards(&Monitor {
            lge_breaks: 2,
            cold_tokens: 12_345,
            ..Default::default()
        });
        assert_eq!(cards.len(), 5);
        assert_eq!(cards[0].value, "2");
        assert_eq!(cards[0].tone, CardTone::Bad);
        assert_eq!(cards[0].note, "a bug, please report it");
        assert_eq!(cards[3].value, "12,345");
        assert_eq!(monitor_cards(&Monitor::default())[0].tone, CardTone::Ok);
    }

    #[test]
    fn causes_and_copies_match_the_page() {
        let cause = |cause: &str, breaks, uncached_tokens| BreakCause {
            cause: cause.into(),
            breaks,
            uncached_tokens,
        };
        let m = Monitor {
            lge_breaks: 1,
            client_breaks: 14,
            causes: vec![
                cause("client: compaction", 9, 1_234_500),
                cause("lge: tool output", 1, 70),
            ],
            copies: Copies {
                from_parent: CopyTotals {
                    sessions: 12,
                    input_tokens: 1_500_000,
                    cached_input_tokens: 1_395_000,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let causes = cause_lines(&m);
        assert_eq!(causes[0], ["client: compaction", "9", "1,234,500"]);
        assert_eq!(
            causes[1],
            ["argus: tool output", "1", "70"],
            "a daemon before the rename"
        );
        assert_eq!(causes[2], ["not recorded (before v0.0.21)", "5", ""]);
        assert_eq!(causes.len(), 3);
        assert_eq!(
            copy_lines(&m),
            [["a copy, sent as its parent was", "12", "1,500,000", "93%"]]
        );
        // A daemon before v0.0.21 says neither.
        assert!(cause_lines(&Monitor::default()).is_empty() && copy_lines(&Monitor::default()).is_empty());
    }

    #[test]
    fn breaks_keep_only_conversations_with_something_to_show() {
        let prefix = Prefix {
            conversations: vec![
                PrefixConversation {
                    id: "a".into(),
                    task: "fix [$skill](/x/SKILL.md)".into(),
                    lge_breaks: 1,
                    first_lge_break_item: Some(14),
                    causes: [("client: image", 2), ("lge: tool output", 1), ("client: compaction", 9)]
                        .map(|(cause, breaks)| {
                            (
                                cause.to_string(),
                                CauseCount {
                                    breaks,
                                    uncached_tokens: 0,
                                },
                            )
                        })
                        .into(),
                    ..Default::default()
                },
                PrefixConversation {
                    id: "quiet".into(),
                    ..Default::default()
                },
                PrefixConversation {
                    id: "c".into(),
                    cold_restarts: 1200,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let lines = break_lines(&prefix);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].session.as_ref(), "fix $skill");
        assert_eq!(
            lines[0].changed,
            "Argus changed item 14: a bug, please report it \u{b7} client: compaction 9 \u{b7} client: image 2 \
             \u{b7} argus: tool output 1"
        );
        assert_eq!(
            &lines[0].changed[..lines[0].bug],
            "Argus changed item 14: a bug, please report it"
        );
        assert_eq!(lines[1].session.as_ref(), "c");
        assert_eq!((lines[1].changed.as_ref(), lines[1].bug), ("", 0));
        assert_eq!(lines[1].cold_restarts.as_ref(), "1,200");
    }

    #[test]
    fn share_parses_like_number_or_zero() {
        assert_eq!(parse_share("0.25"), 0.25);
        assert_eq!(parse_share(" .5 "), 0.5);
        assert_eq!(parse_share(""), 0.0);
        assert_eq!(parse_share("abc"), 0.0);
        assert_eq!(parse_share("NaN"), 0.0);
        assert_eq!(parse_share("inf"), 0.0);
        assert_eq!(parse_share("1.5"), 1.5); // the daemon decides what to keep
        let patch = SettingsPatch {
            holdout_share: Some(0.25),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&patch).unwrap(), r#"{"holdout_share":0.25}"#);
    }

    #[test]
    fn the_columns_fit_the_page() {
        // The narrowest card of a pair, and the page in the smallest window.
        assert_fits(HoldoutTable::COLS, HALF);
        assert_fits(Causes::COLS, HALF);
        assert_fits(Starts::COLS, HALF);
        assert_fits(BreakTable::COLS, 668.);
    }

    fn analysis() -> WhatIfAnalysis {
        let run = |compactions| Run {
            compactions,
            ..Default::default()
        };
        WhatIfAnalysis {
            session_id: "0123456789abcdef".into(),
            work_requests: 1234,
            limit: 272_000,
            limit_source: "config".into(),
            confidence: "ok".into(),
            model_run: run(2),
            error_pct: ErrorPct {
                cost: 3.25,
                ..Default::default()
            },
            candidates: vec![
                Candidate {
                    limit: Some(100_000),
                    thrash: true,
                    ..Default::default()
                },
                Candidate {
                    limit: Some(150_000),
                    delta_pct: Some(-12.5),
                    run: run(5),
                    ..Default::default()
                },
                Candidate {
                    limit: Some(200_000),
                    delta_pct: Some(4.4),
                    run: run(3),
                    ..Default::default()
                },
                Candidate {
                    limit: Some(272_000),
                    flags: vec!["session limit".into()],
                    ..Default::default()
                },
                Candidate {
                    limit: Some(300_000),
                    ..Default::default()
                },
                Candidate::default(),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn whatif_matches_the_page() {
        let w = CompactWhatIf {
            days: 30,
            sessions: vec![analysis()],
            caveats: vec!["An estimate.".into(), "Weights are relative.".into()],
            ..Default::default()
        };
        let WhatIfBody::Blocks { blocks, footer } = whatif_body(&w, &[]) else {
            panic!("blocks expected");
        };
        assert_eq!(blocks.len(), 1);
        let b = &blocks[0];
        assert_eq!(b.title, "session 01234567");
        assert!(!b.matched);
        assert_eq!(b.detail, " (1,234 requests, limit 272,000, config, confidence ok)");
        assert_eq!(
            b.lines,
            [
                "At 100,000: Codex would compact every few requests; no saving is shown.",
                "At 150,000: about 13% less weighted input cost, 3 more compactions, Codex works from a summary \
                 after each.",
                "At 200,000: about 4% more weighted input cost, 1 more compactions, Codex works from a summary \
                 after each.",
                "At 300,000: no estimate.",
            ]
        );
        assert_eq!(
            b.accuracy,
            "The model at the current limit is off by 3.3% from your measured totals."
        );
        assert_eq!(
            footer,
            "An estimate. Weights are relative. Set model_auto_compact_token_limit in ~/.codex/config.toml \
             yourself if you decide to: Argus never writes that file."
        );

        let known = SessionRow {
            id: "0123456789abcdef".into(),
            task: "port [@ui.html](x)".into(),
            ..Default::default()
        };
        let WhatIfBody::Blocks { blocks, .. } = whatif_body(&w, &[known]) else {
            panic!("blocks expected");
        };
        assert_eq!(blocks[0].title, "port @ui.html");
        assert!(blocks[0].matched);

        let none = whatif_body(
            &CompactWhatIf {
                days: 30,
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            none,
            WhatIfBody::Empty("No long session in Codex's session files of the last 30 days.".into())
        );
        let no_caveats = whatif_body(
            &CompactWhatIf {
                sessions: vec![analysis()],
                ..Default::default()
            },
            &[],
        );
        let WhatIfBody::Blocks { footer, .. } = no_caveats else {
            panic!("blocks expected");
        };
        assert!(footer.starts_with("Set model_auto_compact_token_limit"));
    }
}

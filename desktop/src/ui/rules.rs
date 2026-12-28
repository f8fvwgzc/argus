//! Rules page: what the rules did in numbers, every rule with its mode (off, shadow, on), and the
//! skeleton cohorts.
//!
//! The numbers, the help text and the requests are those of the web page's Rules tab
//! (`.notes/map_web-ui.md` §4.2, `#p_rules` in `crates/argus-proxy/src/ui.html`). Its nine columns
//! are seven here, so that the whole table fits the page: the tokens before are the quiet line
//! under the tokens removed, and the judged outputs the one under the recovery rate. Its
//! `<select>` is three small buttons:
//!
//! - a mode change sends `POST settings {"rules": {<id>: <mode>}}`;
//! - Re-enable sends `POST settings {"clear_demotion": <id>}`, after a confirmation (it undoes a
//!   demotion Argus made because the rule's outputs were recovered too often). Such a rule is
//!   named over the table with the whole reason, next to its button.
//!
//! One write is in flight at a time; each ends with a toast and a status refresh. Both tables are
//! `DataTable`s laid out by [`sheet`]; the rules are always all shown.
//!
//! [`content_width`], [`data_table`], the row heights, [`mode_buttons`], [`PendingMode`] and
//! [`error_text`] are shared with the other pages.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, WeakEntity, Window, div, px,
};
use gpui_component::button::{Button, ButtonGroup};
use gpui_component::notification::Notification;
use gpui_component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, IconName, Selectable as _, Sizable as _, Size, WindowExt as _, h_flex, v_flex};

use crate::api::models::{Cohort, RuleRow, Settings, SettingsPatch, Status, Thresholds};
use crate::api::{self, ApiError};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache::{self, num_cell};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, middle};
use crate::ui::widgets::{self, UNKNOWN, counted, n, pct, rate};

/// The page's `MODES`.
const MODES: [&str; 3] = ["off", "shadow", "on"];
/// Modes a `measure_only` rule offers.
const MEASURE_MODES: [&str; 2] = ["off", "shadow"];
/// Row height of a table with two lines in a cell.
pub(crate) const TWO_LINES: Pixels = px(44.);
/// Row height of single-line tables (DESIGN.md: table rows 36 px).
pub(crate) const ROW: Pixels = px(36.);
/// Header row height of every table.
pub(crate) const HEADER_ROW: Pixels = px(32.);
/// What the window shows besides the rows of the cohorts table, scrolled to it: the page's header,
/// the title of the card and its button.
const AROUND_COHORTS: f32 = 276.;

// ------------------------------------------------------------------------------------------
// Data: what the page computes per row (pure, tested below)
// ------------------------------------------------------------------------------------------

/// The Status cell of a rule, first match wins (`ui.html` render of `#rules`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleStatus {
    /// `in shadow`; the reason and a Re-enable button stand over the table.
    Demoted(String),
    /// `healthy` in the accent colour.
    Healthy,
    /// `judging`, dim: a lossy rule with judged outputs that is not healthy yet.
    Judging,
    /// Nothing.
    Blank,
}

/// The rules in words: the id, a name, and what the rule does to an output (`docs/PROXY.md`, "The
/// rules for tool outputs").
const NAMES: [(&str, &str, &str); 14] = [
    (
        "check",
        "Tests and builds",
        "A test, lint or build run becomes its failures and warnings, or one line when it passed.",
    ),
    (
        "search_cap",
        "Searches",
        "A search with many matches keeps the lines that matter most, and names the files left out.",
    ),
    (
        "repeat_pointer",
        "Same output",
        "The same output a second time becomes one line that points to the first.",
    ),
    (
        "skeleton",
        "File outlines",
        "In a file read whole, functions the task is not about are cut to their first lines.",
    ),
    (
        "inert",
        "Repeated lines",
        "A line that repeats is sent once with its count. Colour codes and spaces at the ends of lines go.",
    ),
    (
        "path_fold",
        "Lists of paths",
        "A long list of paths is grouped by folder.",
    ),
    (
        "json_minify",
        "Spaces in JSON",
        "JSON loses the spaces and line breaks between its values.",
    ),
    (
        "line_clip",
        "Long lines",
        "A match in a very long line keeps the part around it.",
    ),
    (
        "noise",
        "Progress lines",
        "The progress lines of an install, a download or a git command that went well are left out.",
    ),
    (
        "lockfile",
        "Lock files",
        "A lock file read whole becomes its list of packages and versions.",
    ),
    (
        "long_output",
        "Long outputs",
        "Of an output of more than 4,000 tokens that no other rule can read, the first and last lines stay, what \
         failed and why, and lines unlike the others. The whole text is kept in a file that Codex can open.",
    ),
    (
        "repeat_lines",
        "Already above",
        "Lines a command prints a second time, while the first copy is still in the request, become one line that \
         names the place.",
    ),
    (
        "rerun_delta",
        "Repeated runs",
        "Counts what it would save to send only what changed since the last run. Nothing is changed.",
    ),
    (
        "read_delta",
        "Repeated reads",
        "Counts what it would save to send only what changed since the last read. Nothing is changed.",
    ),
];

/// The name of a rule and what it does: its id and nothing for one this app does not know.
fn in_words(id: &str) -> (&str, &'static str) {
    match NAMES.iter().find(|(known, ..)| *known == id) {
        Some((_, name, does)) => (name, does),
        None => (id, ""),
    }
}

/// One row of the rules table, formatted.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleLine {
    pub id: SharedString,
    /// Its id where this app has no name for it (a rule of a newer daemon).
    pub name: SharedString,
    /// What it does, in a sentence; empty for a rule this app does not know.
    pub does: &'static str,
    /// `kind` with its first `_` replaced by a space (`measure only`).
    pub kind: SharedString,
    /// The modes offered: `off/shadow/on`, or `off/shadow` for a `measure_only` rule.
    pub modes: &'static [&'static str],
    /// The selected mode, as the page selects its `<option>`.
    pub selected: Option<&'static str>,
    pub outputs: SharedString,
    pub removed: SharedString,
    /// `of 20,322`: the tokens before; empty while the rule shortened nothing.
    pub removed_of: SharedString,
    /// The tokens before and after, in words; empty while the rule shortened nothing.
    pub before_after: SharedString,
    pub would_save: SharedString,
    /// `of 7,468`: the tokens of the outputs seen in shadow; empty without one.
    pub would_save_of: SharedString,
    pub recovered: SharedString,
    /// `3 judged`: what the rate is of; empty without one.
    pub judged: SharedString,
    pub status: RuleStatus,
}

/// Formats one `status.rules[]` row: the numbers of the web page.
pub fn rule_line(r: &RuleRow) -> RuleLine {
    let st = &r.stats;
    let measure_only = r.kind == "measure_only";
    let modes: &'static [&'static str] = if measure_only { &MEASURE_MODES } else { &MODES };
    let selected = modes
        .iter()
        .copied()
        .find(|m| r.mode == *m || (measure_only && *m == "shadow" && r.mode == "on"));
    let status = match r.demoted.as_deref() {
        Some(reason) if !reason.is_empty() => RuleStatus::Demoted(reason.to_string()),
        _ if r.healthy => RuleStatus::Healthy,
        _ if r.kind == "lossy" && st.judged != 0 => RuleStatus::Judging,
        _ => RuleStatus::Blank,
    };
    let when = |shown: bool, text: String| if shown { text.into() } else { SharedString::default() };
    let (name, does) = in_words(&r.id);
    RuleLine {
        id: r.id.clone().into(),
        name: name.to_string().into(),
        does,
        kind: r.kind.replacen('_', " ", 1).into(),
        modes,
        selected,
        outputs: n(st.items).into(),
        removed: n(st.tokens_before - st.tokens_after).into(),
        removed_of: when(st.tokens_before != 0, format!("of {}", n(st.tokens_before))),
        before_after: when(
            st.tokens_before != 0,
            format!("{} tokens before, {} after", n(st.tokens_before), n(st.tokens_after)),
        ),
        would_save: n(st.shadow_tokens_before - st.shadow_tokens_after).into(),
        would_save_of: when(
            st.shadow_tokens_before != 0,
            format!("of {}", n(st.shadow_tokens_before)),
        ),
        recovered: rate(r.rate).into(),
        judged: when(st.judged != 0, format!("{} judged", n(st.judged))),
        status,
    }
}

impl RuleLine {
    /// Under the name: the id, which the documentation and the settings file use, and the kind.
    fn under(&self) -> SharedString {
        if self.name == self.id {
            return self.kind.clone();
        }
        format!("{} · {}", self.id, self.kind).into()
    }
}

/// One number over the tables: its name, its value and a quiet line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFact {
    pub label: &'static str,
    pub value: SharedString,
    pub note: SharedString,
}

/// What all rules did together. A value nothing is known about is an en dash.
pub fn rule_facts(rules: &[RuleRow]) -> Vec<RuleFact> {
    let fact = |label, value: String, note: String| RuleFact {
        label,
        value: if rules.is_empty() { UNKNOWN.into() } else { value.into() },
        note: if rules.is_empty() {
            SharedString::default()
        } else {
            note.into()
        },
    };
    let sum = |count: fn(&RuleRow) -> i64| rules.iter().map(count).sum::<i64>();
    let or_none_yet = |seen: i64, note: String| if seen == 0 { "none yet".to_string() } else { note };
    let (before, after) = (sum(|r| r.stats.tokens_before), sum(|r| r.stats.tokens_after));
    let outputs = sum(|r| r.stats.items);
    let at_work = rules.iter().filter(|r| r.stats.items != 0).count();
    let seen = sum(|r| r.stats.shadow_items);
    let would_save = sum(|r| r.stats.shadow_tokens_before - r.stats.shadow_tokens_after);
    let (judged, recovered) = (sum(|r| r.stats.judged), sum(|r| r.stats.recovered));
    let running = |mode: &str| rules.iter().filter(|r| runs_in(r) == mode).count();
    vec![
        fact(
            "Tokens removed",
            n(before - after),
            or_none_yet(before, format!("{} of {}", pct(before - after, before), n(before))),
        ),
        fact(
            "Outputs shortened",
            n(outputs),
            or_none_yet(outputs, format!("by {}", counted(at_work, "rule"))),
        ),
        fact(
            "Shadow would save",
            n(would_save),
            or_none_yet(seen, format!("tokens in {}", counted(seen, "output"))),
        ),
        fact(
            "Recovered",
            rate((judged != 0).then(|| recovered as f64 / judged as f64)),
            or_none_yet(judged, format!("{} of {} judged", n(recovered), n(judged))),
        ),
        fact(
            "Rules on",
            format!("{} of {}", running("on"), rules.len()),
            format!("{} in shadow, {} off", running("shadow"), running("off")),
        ),
    ]
}

/// The mode a rule runs in: a demoted one, and one that only measures, is in shadow when it is on.
fn runs_in(r: &RuleRow) -> &str {
    let held = r.kind == "measure_only" || r.demoted.as_deref().is_some_and(|reason| !reason.is_empty());
    if held && r.mode == "on" { "shadow" } else { &r.mode }
}

/// The help note above the rules table: its text and the byte ranges shown in bold
/// (`off`, `shadow`, `on`), with the thresholds filled in like the page's `th_*` spans. The last
/// sentence is for the narrower columns here.
pub fn rules_note(th: &Thresholds) -> (String, Vec<Range<usize>>) {
    let parts: [(String, bool); 15] = [
        ("Each rule runs ".into(), false),
        ("off".into(), true),
        (", in ".into(), false),
        ("shadow".into(), true),
        (
            " (what it would save is counted, the output is sent as it is) or ".into(),
            false,
        ),
        ("on".into(), true),
        (
            ". A change applies to outputs seen from then on; outputs already sent keep their bytes. A lossy rule \
             whose outputs are recovered (re-run, re-read) more than "
                .into(),
            false,
        ),
        (rate(Some(th.demote_above)), false),
        (" of the time over at least ".into(), false),
        (n(th.min_judged), false),
        (" judged outputs moves to shadow by itself; below ".into(), false),
        (rate(Some(th.healthy_below)), false),
        (
            " it is healthy. Counts are over the stored sessions of the last ".into(),
            false,
        ),
        (th.window_days.to_string(), false),
        (" days. Removed and Would save are tokens.".into(), false),
    ];
    let mut text = String::new();
    let mut bold = Vec::new();
    for (part, is_bold) in parts {
        let start = text.len();
        text.push_str(&part);
        if is_bold {
            bold.push(start..text.len());
        }
    }
    (text, bold)
}

/// One row of the cohorts table, formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CohortLine {
    pub cohort: SharedString,
    pub reads: SharedString,
    pub would_save: SharedString,
    pub patched: SharedString,
}

/// Formats one `status.cohorts[]` row.
pub fn cohort_line(c: &Cohort) -> CohortLine {
    CohortLine {
        cohort: c.cohort.clone().into(),
        reads: n(c.reads).into(),
        would_save: n(c.would_save_tokens).into(),
        patched: n(c.patched_within_5).into(),
    }
}

/// What a mode button says once its change went through.
fn mode_phrase(mode: &str) -> &str {
    match mode {
        "shadow" => "in shadow",
        other => other,
    }
}

// ------------------------------------------------------------------------------------------
// Shared helpers (also used by the other pages)
// ------------------------------------------------------------------------------------------

/// The text the page shows for a failed call: the daemon's `error` field when it sent one.
pub(crate) fn error_text(error: &ApiError) -> String {
    match error {
        ApiError::Status { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// Text with some ranges in bold.
pub(crate) fn bold_ranges(text: String, bold: Vec<Range<usize>>) -> StyledText {
    StyledText::new(text).with_highlights(bold.into_iter().map(|range| {
        (
            range,
            HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            },
        )
    }))
}

/// Width of a full page's content (window minus sidebar and padding), for responsive layouts.
pub(crate) fn content_width(window: &Window, cx: &App) -> f32 {
    (window.viewport_size().width - super::parts::sidebar_width(cx) - theme::XXL * 2.).as_f32()
}

/// The `DataTable` look shared by the tabs: no outer border (the pane has one), no bounce, 32 px
/// header and the given row height.
pub(crate) fn data_table<D: TableDelegate>(state: &Entity<TableState<D>>, row: Pixels) -> DataTable<D> {
    DataTable::new(state)
        .stripe(false)
        .bordered(false)
        .scroll_bounce(false)
        .header_row_height(HEADER_ROW)
        .with_size(Size::Size(row))
}

/// The modes of something as small buttons next to each other, the chosen one in the accent
/// colour. `busy`: a write is under way, so none can be pressed; `saving`: it is this one's.
pub(crate) fn mode_buttons(
    id: impl Into<ElementId>,
    labels: &'static [&'static str],
    selected: Option<usize>,
    busy: bool,
    saving: bool,
    p: &Palette,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    ButtonGroup::new(id)
        .xsmall()
        .outline()
        .disabled(busy)
        .children(labels.iter().enumerate().map(|(ix, label)| {
            let selected = selected == Some(ix);
            Button::new(*label)
                .label(*label)
                .selected(selected)
                .text_color(if selected { p.accent } else { p.dim })
                .when(selected, |button| button.bg(p.accent_soft))
                .loading(saving && selected)
        }))
        .on_click(move |clicked: &Vec<usize>, window, cx| {
            if let Some(ix) = clicked.first().copied().filter(|ix| *ix < labels.len()) {
                on_pick(ix, window, cx);
            }
        })
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// A column of numbers that takes its part of the width too: in a table of mostly numbers over a
/// whole page they would else all stand at its right end, far from the names.
const fn spread_number(key: &'static str, name: &'static str, width: f32) -> Col {
    Col {
        grow: 1.,
        ..Col::number(key, name, width)
    }
}

/// Delegate of the rules table. It shows what the view hands it and calls back for a change.
pub struct RuleTable {
    view: WeakEntity<RulesView>,
    /// The rules, with the mode of a change that is under way.
    rows: Vec<RuleLine>,
    /// The rule whose mode is being saved.
    saving: Option<SharedString>,
    /// A write is in flight: no other may start.
    busy: bool,
    fit: Fit,
}

impl Fitted for RuleTable {
    /// Together no wider than the page in the smallest window.
    const COLS: &'static [Col] = &[
        Col::text("rule", "Rule", 118., 2.),
        Col::text("mode", "Mode", 114., 1.),
        spread_number("outputs", "Outputs", 73.),
        spread_number("removed", "Removed", 86.),
        spread_number("would_save", "Would save", 95.),
        spread_number("recovered", "Recovered", 88.),
        Col::text("status", "Status", 76., 1.),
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

impl RuleTable {
    fn mode_control(&self, row_ix: usize, row: &RuleLine, p: &Palette) -> AnyElement {
        let (view, id, modes) = (self.view.clone(), row.id.clone(), row.modes);
        mode_buttons(
            ("rule-mode", row_ix),
            modes,
            modes.iter().position(|mode| row.selected == Some(*mode)),
            self.busy,
            self.saving.as_ref() == Some(&row.id),
            p,
            move |ix, window, cx| {
                view.update(cx, |this, cx| this.set_mode(id.clone(), modes[ix], window, cx))
                    .ok();
            },
        )
    }
}

impl TableDelegate for RuleTable {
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
        let cell = match col_ix {
            0 => {
                let (name, under) = (row.name.clone(), row.under());
                v_flex()
                    .id(("rule-name", row_ix))
                    .w_full()
                    .tooltip(widgets::wide_tip(
                        format!("{}\n{name}: {under}", row.does).trim_start().to_string(),
                    ))
                    .child(div().truncate().child(name))
                    .child(quiet_line(under, &p))
                    .into_any_element()
            }
            1 => self.mode_control(row_ix, row, &p),
            2 => num_cell(row.outputs.clone()),
            3 => {
                let tip = row.before_after.clone();
                div()
                    .id(("rule-removed", row_ix))
                    .w_full()
                    .when(!tip.is_empty(), |cell| {
                        cell.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .child(number_over(row.removed.clone(), row.removed_of.clone(), &p))
                    .into_any_element()
            }
            4 => number_over(row.would_save.clone(), row.would_save_of.clone(), &p),
            5 => number_over(row.recovered.clone(), row.judged.clone(), &p),
            _ => status_cell(row_ix, &row.status, &p),
        };
        middle(cell)
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row("No rule data yet.".into(), &theme::palette(cx))
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        let with =
            |value: &SharedString, under: &SharedString| format!("{value} {under}").trim_end().to_string().into();
        Some(match col_ix {
            0 => with(&row.name, &row.under()),
            1 => row.selected.unwrap_or_default().into(),
            2 => row.outputs.clone(),
            3 => with(&row.removed, &row.removed_of),
            4 => with(&row.would_save, &row.would_save_of),
            5 => with(&row.recovered, &row.judged),
            _ => status_words(&row.status),
        })
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// The second line of a cell.
fn quiet_line(text: SharedString, p: &Palette) -> Div {
    div().truncate().text_size(theme::LABEL).text_color(p.dim).child(text)
}

/// A number, and the line under it that says what it is of. The column aligns both.
pub(crate) fn number_over(value: SharedString, under: SharedString, p: &Palette) -> AnyElement {
    v_flex()
        .w_full()
        .font_features(theme::tabular())
        .child(div().truncate().child(value))
        .when(!under.is_empty(), |cell| cell.child(quiet_line(under, p)))
        .into_any_element()
}

/// The word of the Status column.
fn status_words(status: &RuleStatus) -> SharedString {
    match status {
        RuleStatus::Demoted(_) => "in shadow".into(),
        RuleStatus::Healthy => "healthy".into(),
        RuleStatus::Judging => "judging".into(),
        RuleStatus::Blank => SharedString::default(),
    }
}

/// The Status column. Why a rule is in shadow stands over the table, and here in a tooltip.
fn status_cell(row_ix: usize, status: &RuleStatus, p: &Palette) -> AnyElement {
    let words = div()
        .id(("rule-status", row_ix))
        .w_full()
        .truncate()
        .child(status_words(status));
    match status {
        RuleStatus::Demoted(reason) => {
            let tip = demoted_words(reason);
            words
                .text_color(p.warn)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element()
        }
        RuleStatus::Healthy => words.text_color(p.accent).into_any_element(),
        RuleStatus::Judging | RuleStatus::Blank => words.text_color(p.dim).into_any_element(),
    }
}

/// Where a demoted rule is, and why.
fn demoted_words(reason: &str) -> SharedString {
    format!("in shadow: {reason}").into()
}

/// Delegate of the cohorts table.
#[derive(Default)]
pub struct CohortTable {
    rows: Vec<CohortLine>,
    fit: Fit,
}

impl Fitted for CohortTable {
    const COLS: &'static [Col] = &[
        Col::text("cohort", "Language and size", 148., 2.),
        spread_number("reads", "Reads", 74.),
        spread_number("would_save", "Would save", 95.),
        spread_number("patched", "Patched within 5 calls", 185.),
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

impl TableDelegate for CohortTable {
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
            0 => cache::text_cell(("cohort", row_ix), row.cohort.clone(), Some(&theme::mono(cx))),
            1 => num_cell(row.reads.clone()),
            2 => num_cell(row.would_save.clone()),
            _ => num_cell(row.patched.clone()),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(
            "No first read of an indexed file of 16 KB or more yet.".into(),
            &theme::palette(cx),
        )
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => row.cohort.clone(),
            1 => row.reads.clone(),
            2 => row.would_save.clone(),
            _ => row.patched.clone(),
        })
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

// ------------------------------------------------------------------------------------------
// The view
// ------------------------------------------------------------------------------------------

/// A mode change: in flight, or done and waiting for a snapshot that shows it.
#[derive(Debug, Clone)]
enum Phase {
    InFlight,
    /// The POST answered while this snapshot was shown; the next one carries the change.
    Done(Option<Arc<Status>>),
}

/// A mode the user just chose, shown until a snapshot carries it.
#[derive(Debug, Clone)]
pub(crate) struct PendingMode {
    pub(crate) mode: &'static str,
    phase: Phase,
}

impl PendingMode {
    /// The change starts.
    pub(crate) fn new(mode: &'static str) -> Self {
        Self {
            mode,
            phase: Phase::InFlight,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        matches!(self.phase, Phase::InFlight)
    }

    /// The daemon has stored it, while this snapshot was shown.
    pub(crate) fn done(&mut self, shown: Option<Arc<Status>>) {
        self.phase = Phase::Done(shown);
    }

    /// A finished change is dropped once a newer snapshot shows the daemon's own value.
    pub(crate) fn lasts(&self, now: &Option<Arc<Status>>) -> bool {
        match &self.phase {
            Phase::InFlight => true,
            Phase::Done(seen) => match (seen, now) {
                (Some(seen), Some(now)) => Arc::ptr_eq(seen, now),
                _ => false,
            },
        }
    }
}

/// Rules view.
pub struct RulesView {
    state: Entity<AppState>,
    rules: Entity<TableState<RuleTable>>,
    cohorts: Entity<TableState<CohortTable>>,
    /// The snapshot the rows were built from.
    shown: Option<Arc<Status>>,
    facts: Vec<RuleFact>,
    lines: Vec<RuleLine>,
    note: (String, Vec<Range<usize>>),
    /// Mode changes not yet visible in a snapshot (rule id -> requested mode).
    pending: BTreeMap<SharedString, PendingMode>,
    /// The rule whose Re-enable is in flight.
    enabling: Option<SharedString>,
    /// (rules, demoted, cohorts) last logged.
    logged: Option<(usize, usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl RulesView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rules = RuleTable {
            view: cx.weak_entity(),
            rows: Vec::new(),
            saving: None,
            busy: false,
            fit: Fit::default(),
        };
        let rules = cx.new(|cx| cache::read_only_table(rules, window, cx));
        let cohorts = cx.new(|cx| cache::read_only_table(CohortTable::default(), window, cx));
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.sync(cx))];
        let mut this = Self {
            state,
            rules,
            cohorts,
            shown: None,
            facts: Vec::new(),
            lines: Vec::new(),
            note: (String::new(), Vec::new()),
            pending: BTreeMap::new(),
            enabling: None,
            logged: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// Rebuilds the rows when the status snapshot changed (AppState notifies for other
    /// reasons too: messages, projects, the connection).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let status = self.state.read(cx).status.clone();
        let same = match (&status, &self.shown) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.pending.retain(|_, pending| pending.lasts(&status));
        self.shown = status.clone();
        let Some(status) = status else {
            cx.notify();
            return;
        };
        self.facts = rule_facts(&status.rules);
        self.lines = status.rules.iter().map(rule_line).collect();
        self.note = rules_note(&status.thresholds);
        let rows: Vec<CohortLine> = status.cohorts.iter().map(cohort_line).collect();
        let demoted = self
            .lines
            .iter()
            .filter(|l| matches!(l.status, RuleStatus::Demoted(_)))
            .count();
        let counts = (self.lines.len(), demoted, rows.len());
        if self.logged != Some(counts) {
            info!(
                "rules tab: {} rules ({} demoted, modes {}), {} cohort rows",
                counts.0,
                counts.1,
                self.lines
                    .iter()
                    .map(|l| format!("{}={}", l.id, l.selected.unwrap_or("?")))
                    .collect::<Vec<_>>()
                    .join(" "),
                counts.2
            );
            self.logged = Some(counts);
        }
        self.cohorts.update(cx, |table, cx| {
            if table.delegate().rows != rows {
                table.delegate_mut().rows = rows;
                cx.notify();
            }
        });
        self.show_rules(cx);
        cx.notify();
    }

    /// Hands the rules to their table, with the change that is under way.
    fn show_rules(&self, cx: &mut Context<Self>) {
        let rows: Vec<RuleLine> = self
            .lines
            .iter()
            .map(|line| RuleLine {
                selected: self.shown_mode(line),
                ..line.clone()
            })
            .collect();
        let saving = self.pending.iter().find(|(_, pending)| pending.in_flight());
        let saving = saving.map(|(id, _)| id.clone());
        let busy = self.busy();
        self.rules.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            if delegate.rows != rows || delegate.saving != saving || delegate.busy != busy {
                delegate.rows = rows;
                delegate.saving = saving;
                delegate.busy = busy;
                cx.notify();
            }
        });
    }

    /// True while a write is in flight (writes are serialised: two concurrent `POST settings`
    /// can lose one of them, `.notes/map_api.md` §3).
    fn busy(&self) -> bool {
        self.enabling.is_some() || self.pending.values().any(PendingMode::in_flight)
    }

    /// The mode a rule shows: a change in progress wins over the snapshot.
    fn shown_mode(&self, line: &RuleLine) -> Option<&'static str> {
        self.pending.get(&line.id).map(|p| p.mode).or(line.selected)
    }

    /// `POST settings {"rules": {<id>: <mode>}}`, like the page's `<select>` change.
    fn set_mode(&mut self, id: SharedString, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let current = self
            .lines
            .iter()
            .find(|l| l.id == id)
            .and_then(|line| self.shown_mode(line));
        if current == Some(mode) {
            return; // a <select> fires no change when the same option is picked
        }
        self.pending.insert(id.clone(), PendingMode::new(mode));
        self.show_rules(cx);
        cx.notify();
        let patch = SettingsPatch {
            rules: Some(BTreeMap::from([(id.to_string(), mode.to_string())])),
            ..Default::default()
        };
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(_) => {
                        let seen = this.shown.clone();
                        if let Some(pending) = this.pending.get_mut(&id) {
                            pending.done(seen);
                        }
                        window.push_notification(
                            Notification::success(format!("\"{}\" now runs {}.", in_words(&id).0, mode_phrase(mode))),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.pending.remove(&id);
                        info!("rule mode change failed: {error:?}");
                        window.push_notification(
                            Notification::error(error_text(&error)).title("The rule was not changed"),
                            cx,
                        );
                    }
                }
                this.state.update(cx, |s, cx| s.refresh(cx));
                this.show_rules(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks before undoing a demotion.
    fn confirm_enable(&mut self, id: SharedString, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let view = cx.weak_entity();
        let title: SharedString = format!("Re-enable \"{}\"?", in_words(&id).0).into();
        let description: SharedString = format!(
            "Argus moved it to shadow by itself: {reason}. Re-enabling removes the demotion, so new outputs get \
             the rule's mode again, and its recovery rate is counted afresh from now."
        )
        .into();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let id = id.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .show_cancel(true)
                .ok_text("Re-enable")
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let id = id.clone();
                    view.update(cx, |this, cx| this.clear_demotion(id, window, cx)).ok();
                    true
                })
        });
    }

    /// `POST settings {"clear_demotion": <id>}`, the page's Re-enable.
    fn clear_demotion(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.enabling = Some(id.clone());
        self.show_rules(cx);
        cx.notify();
        let patch = SettingsPatch {
            clear_demotion: Some(id.to_string()),
            ..Default::default()
        };
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.enabling = None;
                match result {
                    Ok(_) => window.push_notification(
                        Notification::success(format!(
                            "\"{}\" is re-enabled: new outputs get its mode again.",
                            in_words(&id).0
                        )),
                        cx,
                    ),
                    Err(error) => {
                        info!("re-enable failed: {error:?}");
                        window.push_notification(
                            Notification::error(error_text(&error)).title("The rule was not re-enabled"),
                            cx,
                        );
                    }
                }
                this.state.update(cx, |s, cx| s.refresh(cx));
                this.show_rules(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The rules Argus moved to shadow by itself, each with its reason and the way back.
    fn demotions(&self, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let demoted = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(ix, line)| match &line.status {
                RuleStatus::Demoted(reason) => Some((ix, line, reason.clone())),
                _ => None,
            });
        demoted
            .map(|(ix, line, reason)| {
                let id = line.id.clone();
                let words = demoted_words(&reason);
                let enabling = self.enabling.as_ref() == Some(&id);
                h_flex()
                    .w_full()
                    .flex_none()
                    .gap(theme::MD)
                    .px(theme::LG)
                    .pb(theme::SM)
                    .child(div().flex_none().child(line.name.clone()))
                    .child(div().min_w_0().text_color(p.warn).child(words))
                    .child(
                        Button::new(("rule-enable", ix))
                            .label("Re-enable")
                            .xsmall()
                            .outline()
                            .flex_none()
                            .loading(enabling)
                            .disabled(self.busy())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_enable(id.clone(), reason.clone(), window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn rules_pane(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (note, bold) = self.note.clone();
        let note = div().max_w(theme::READING_WIDTH).child(bold_ranges(note, bold));
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Shortening rules", None, p))
            .child(cache::note(note, p))
            .children(self.demotions(p, cx))
            .child(sheet::table_box("rules-all", &self.rules, TWO_LINES, cx))
            .into_any_element()
    }

    fn cohorts_pane(&self, p: &Palette, cx: &App) -> AnyElement {
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header(
                "Skeletons of first reads, by language and size (measured)",
                None,
                p,
            ))
            .child(sheet::table_box("rules-cohorts-all", &self.cohorts, ROW, cx))
            .into_any_element()
    }
}

impl Render for RulesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if self.shown.is_none() {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus shows the rules as soon as the proxy answers.",
                &p,
            );
        }
        let page = content_width(window, cx);
        // There are a dozen rules, and each has a switch: none is behind a button.
        sheet::fit(&self.rules, page, self.lines.len(), cx);
        let most = sheet::rows_that_fit(window, ROW, AROUND_COHORTS);
        sheet::fit(&self.cohorts, page, most, cx);
        let facts = self
            .facts
            .iter()
            .map(|fact| Fact::new(fact.label, fact.value.clone()).note(fact.note.clone()))
            .collect();
        sheet::sheet(
            "rules-page",
            [
                sheet::facts(facts, &p),
                self.rules_pane(&p, cx),
                self.cohorts_pane(&p, cx),
            ],
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::api::models::RuleStats;

    fn rule(id: &str, kind: &str, mode: &str) -> RuleRow {
        RuleRow {
            id: id.into(),
            kind: kind.into(),
            mode: mode.into(),
            ..Default::default()
        }
    }

    #[test]
    fn modes_follow_the_page_select() {
        let line = rule_line(&rule("check", "lossy", "shadow"));
        assert_eq!(line.modes, &["off", "shadow", "on"]);
        assert_eq!(line.selected, Some("shadow"));
        // measure_only offers off/shadow and shows `on` as shadow.
        let line = rule_line(&rule("rerun_delta", "measure_only", "on"));
        assert_eq!(line.modes, &["off", "shadow"]);
        assert_eq!(line.selected, Some("shadow"));
        assert_eq!(line.kind, "measure only");
        assert_eq!(rule_line(&rule("x", "lossy", "weird")).selected, None);
    }

    #[test]
    fn kind_replaces_only_the_first_underscore() {
        assert_eq!(rule_line(&rule("x", "a_b_c", "on")).kind, "a b_c");
    }

    #[test]
    fn a_rule_has_a_name_and_keeps_its_id_in_sight() {
        let line = rule_line(&rule("long_output", "lossy", "on"));
        assert_eq!(
            (line.name.as_ref(), line.under().as_ref()),
            ("Long outputs", "long_output · lossy")
        );
        assert!(line.does.contains("more than 4,000 tokens") && line.does.contains("whole text"));
        let line = rule_line(&rule("repeat_lines", "lossy", "on"));
        assert_eq!(
            (line.name.as_ref(), line.under().as_ref()),
            ("Already above", "repeat_lines · lossy")
        );
        assert!(line.does.contains("a second time") && line.does.ends_with("one line that names the place."));
        // Of a newer daemon.
        let line = rule_line(&rule("next_rule", "measure_only", "on"));
        assert_eq!(
            (line.name.as_ref(), line.under().as_ref()),
            ("next_rule", "measure only")
        );
        assert_eq!(line.does, "");
        for (id, name, does) in NAMES {
            assert!(does.ends_with('.'), "{id}: {does}");
            // Whole in the column's smallest width, seen in a picture.
            assert!(name.len() <= 16, "{id}: {name}");
        }
    }

    #[test]
    fn numbers_and_status_match_the_page() {
        let mut r = rule("search_cap", "lossy", "on");
        r.stats = RuleStats {
            items: 1234,
            tokens_before: 50_000,
            tokens_after: 20_000,
            shadow_tokens_before: 900,
            shadow_tokens_after: 100,
            judged: 3,
            ..Default::default()
        };
        r.rate = Some(1.0 / 3.0);
        let line = rule_line(&r);
        assert_eq!(line.outputs, "1,234");
        assert_eq!(
            (line.removed.as_ref(), line.removed_of.as_ref()),
            ("30,000", "of 50,000")
        );
        assert_eq!(line.before_after, "50,000 tokens before, 20,000 after");
        assert_eq!(
            (line.would_save.as_ref(), line.would_save_of.as_ref()),
            ("800", "of 900")
        );
        assert_eq!((line.recovered.as_ref(), line.judged.as_ref()), ("33.3%", "3 judged"));
        assert_eq!(line.status, RuleStatus::Judging);

        r.healthy = true;
        assert_eq!(rule_line(&r).status, RuleStatus::Healthy);
        r.demoted = Some("recovered 20% of 250".into());
        assert_eq!(rule_line(&r).status, RuleStatus::Demoted("recovered 20% of 250".into()));
        // An empty reason is falsy in JS.
        r.demoted = Some(String::new());
        assert_eq!(rule_line(&r).status, RuleStatus::Healthy);

        let lossless = rule_line(&RuleRow {
            stats: RuleStats {
                judged: 9,
                ..Default::default()
            },
            ..rule("inert", "lossless", "on")
        });
        assert_eq!(lossless.status, RuleStatus::Blank);
        let idle = rule_line(&rule("x", "lossy", "on"));
        assert_eq!((idle.removed.as_ref(), idle.recovered.as_ref()), ("0", "\u{2013}"));
        assert!(
            [idle.removed_of, idle.before_after, idle.would_save_of, idle.judged]
                .iter()
                .all(|quiet| quiet.is_empty()),
            "nothing to add to a rule that did nothing"
        );
    }

    #[test]
    fn the_facts_add_the_rules_up() {
        let mut cap = rule("search_cap", "lossy", "on");
        cap.stats = RuleStats {
            items: 4,
            tokens_before: 20_322,
            tokens_after: 6_028,
            judged: 3,
            recovered: 1,
            ..Default::default()
        };
        let mut skeleton = rule("skeleton", "lossy", "shadow");
        skeleton.stats = RuleStats {
            shadow_items: 3,
            shadow_tokens_before: 7_468,
            shadow_tokens_after: 3_499,
            ..Default::default()
        };
        let mut demoted = rule("check", "lossy", "on");
        demoted.demoted = Some("recovery 18.2% over 240 items".into());
        let rules = [
            cap,
            skeleton,
            demoted,
            rule("read_delta", "measure_only", "on"),
            rule("noise", "lossy", "off"),
        ];
        let words = |facts: Vec<RuleFact>| -> Vec<(String, String)> {
            facts
                .into_iter()
                .map(|f| (f.value.to_string(), f.note.to_string()))
                .collect()
        };
        assert_eq!(
            words(rule_facts(&rules)),
            [
                ("14,294", "70% of 20,322"),
                ("4", "by 1 rule"),
                ("3,969", "tokens in 3 outputs"),
                ("33.3%", "1 of 3 judged"),
                ("1 of 5", "3 in shadow, 1 off"),
            ]
            .map(|(value, note)| (value.to_string(), note.to_string()))
        );
        // Nothing counted yet: a rate of nothing is unknown, the counts are 0.
        let idle = words(rule_facts(&rules[4..]));
        assert_eq!(idle[0], ("0".to_string(), "none yet".to_string()));
        assert_eq!(idle[3], ("\u{2013}".to_string(), "none yet".to_string()));
        // No rule at all: nothing is known.
        assert!(
            words(rule_facts(&[]))
                .iter()
                .all(|(value, note)| value == "\u{2013}" && note.is_empty())
        );
    }

    /// The columns have room for their names (about 7.5 px a letter, and the sides of the cell),
    /// fit a card `narrow` px wide, and fill a wide one.
    pub(crate) fn assert_fits(cols: &[Col], narrow: f32) {
        for col in cols {
            let name = col.name.len() as f32 * 7.5 + 20.;
            assert!(col.width >= name, "{}: {} < {name}", col.name, col.width);
        }
        let total = |card: f32| sheet::spread(cols, card - 18.).iter().sum::<f32>();
        assert!(total(narrow) <= narrow - 18., "{} in {narrow}", total(narrow));
        let left = 1600. - 18. - total(1600.);
        assert!((0. ..cols.len() as f32).contains(&left), "{left} px are not used");
    }

    #[test]
    fn the_columns_fit_the_page() {
        // The page in the smallest window, next to the rail and the sidebar.
        assert_fits(RuleTable::COLS, theme::PAGE_MIN);
        assert_fits(CohortTable::COLS, theme::PAGE_MIN);
    }

    #[test]
    fn note_fills_the_thresholds() {
        let (text, bold) = rules_note(&Thresholds {
            min_judged: 200,
            demote_above: 0.15,
            healthy_below: 0.05,
            window_days: 30,
        });
        assert_eq!(
            text,
            "Each rule runs off, in shadow (what it would save is counted, the output is sent as it is) or on. \
             A change applies to outputs seen from then on; outputs already sent keep their bytes. A lossy rule \
             whose outputs are recovered (re-run, re-read) more than 15.0% of the time over at least 200 judged \
             outputs moves to shadow by itself; below 5.0% it is healthy. Counts are over the stored sessions of \
             the last 30 days. Removed and Would save are tokens."
        );
        let bold: Vec<&str> = bold.into_iter().map(|r| &text[r]).collect();
        assert_eq!(bold, ["off", "shadow", "on"]);
    }

    #[test]
    fn cohorts_are_formatted() {
        let line = cohort_line(&Cohort {
            cohort: "rust:16-64K".into(),
            reads: 12,
            would_save_tokens: 45_678,
            patched_within_5: 2,
        });
        assert_eq!(line.cohort.as_ref(), "rust:16-64K");
        assert_eq!(line.would_save.as_ref(), "45,678");
    }

    #[test]
    fn the_patches_are_the_page_bodies() {
        let mode = SettingsPatch {
            rules: Some(BTreeMap::from([("check".to_string(), "shadow".to_string())])),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&mode).unwrap(), r#"{"rules":{"check":"shadow"}}"#);
        let enable = SettingsPatch {
            clear_demotion: Some("check".into()),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&enable).unwrap(), r#"{"clear_demotion":"check"}"#);
    }

    #[test]
    fn errors_show_the_daemon_message() {
        let error = ApiError::Status {
            status: 400,
            message: "no rule `x`".into(),
        };
        assert_eq!(error_text(&error), "no rule `x`");
        assert_eq!(error_text(&ApiError::Unreachable("down".into())), "down");
    }
}

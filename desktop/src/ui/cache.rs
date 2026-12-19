//! Cache page: the fixed prefix by tool group and the tools never called.
//!
//! The numbers of the web page's Cache panel (`crates/argus-proxy/src/ui.html` `#p_cache`), in
//! server order (nothing is sorted here), with what they add up to on top. Both tables are
//! virtualised `DataTable`s whose rows are rebuilt only when the status snapshot changes, and
//! redrawn only when the rows they show changed.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription,
    Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, h_flex};

use crate::api::models::Status;
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::rules::ROW;
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, middle};
use crate::ui::widgets::{self, Tone, n};

/// The page lists at most this many never-called tools (`ghost_tools.slice(0, 50)`).
pub const GHOSTS_SHOWN: usize = 50;

/// Note of the "Fixed prefix" pane, verbatim; `true` parts are monospace.
pub const PREFIX_NOTE: [(&str, bool); 5] = [
    (
        "What Codex sends at the start of every request, by tool group, since the daemon started. Report only: \
         Argus never changes tool definitions or your configuration. To drop a server you do not use, remove its ",
        false,
    ),
    ("[mcp_servers.<name>]", true),
    (" entry from ", false),
    ("~/.codex/config.toml", true),
    (".", false),
];

/// Note of the "Tools never called" pane.
pub const GHOSTS_NOTE: &str = "Not called since the daemon started, but sent with every request. A call inside an exec \
                               script counts by its name there.";

/// What the page has over and under its tables: the header, the numbers, the words of a card.
const ABOVE_TABLES: f32 = 330.;

/// One row of the "Fixed prefix" table, formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRow {
    pub group: SharedString,
    /// Shows the `MCP` tag.
    pub mcp: bool,
    /// Empty for the Instructions row.
    pub tools: SharedString,
    pub tokens: SharedString,
    /// Its part of the fixed prefix, 0 to 1 in thousandths.
    pub share: u32,
    pub config: SharedString,
}

/// Tokens of the fixed prefix: the instructions and every tool definition.
fn prefix_tokens(s: &Status) -> i64 {
    let fixed = &s.prefix.fixed;
    fixed.instructions_tokens + fixed.groups.iter().map(|g| g.tokens).sum::<i64>()
}

/// The numbers over the tables.
fn fact_row(s: &Status) -> Vec<Fact> {
    let fixed = &s.prefix.fixed;
    let total = prefix_tokens(s);
    let defined: i64 = fixed.groups.iter().map(|g| g.tools).sum();
    let unused: i64 = s.ghost_tools.iter().map(|g| g.tokens).sum();
    let definitions = total - fixed.instructions_tokens;
    vec![
        Fact::new("Fixed prefix", n(total)).note("tokens in each request"),
        Fact::new("Instructions", n(fixed.instructions_tokens)).note(format!(
            "{} of the prefix",
            widgets::pct(fixed.instructions_tokens, total)
        )),
        Fact::new("Tool definitions", n(definitions)).note(format!(
            "{} tools in {} groups",
            n(defined),
            n(fixed.groups.len() as i64)
        )),
        Fact::new("Never called", n(s.ghost_tools.len() as i64)).note("tools, so far"),
        Fact::new("Unused definitions", n(unused)).note(format!("{} of the prefix", widgets::pct(unused, total))),
    ]
}

/// The `#groups` table: the Instructions row first, then one row per tool group.
pub fn group_rows(s: &Status) -> Vec<GroupRow> {
    let fixed = &s.prefix.fixed;
    let total = prefix_tokens(s).max(1);
    let share = |tokens: i64| (tokens.max(0) * 1000 / total) as u32;
    std::iter::once(GroupRow {
        group: "Instructions".into(),
        mcp: false,
        tools: SharedString::default(),
        tokens: n(fixed.instructions_tokens).into(),
        share: share(fixed.instructions_tokens),
        config: SharedString::default(),
    })
    .chain(fixed.groups.iter().map(|g| GroupRow {
        group: g.group.clone().into(),
        mcp: g.mcp,
        tools: n(g.tools).into(),
        tokens: n(g.tokens).into(),
        share: share(g.tokens),
        config: g.config.clone().into(),
    }))
    .collect()
}

/// One row of the "Tools never called" table, formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhostRow {
    pub name: SharedString,
    pub group: SharedString,
    pub tokens: SharedString,
    pub requests_seen: SharedString,
}

/// The `#ghosts` table: the first [`GHOSTS_SHOWN`] never-called tools, in server order.
pub fn ghost_rows(s: &Status) -> Vec<GhostRow> {
    s.ghost_tools
        .iter()
        .take(GHOSTS_SHOWN)
        .map(|g| GhostRow {
            name: g.name.clone().into(),
            group: g.group.clone().into(),
            tokens: n(g.tokens).into(),
            requests_seen: n(g.requests_seen).into(),
        })
        .collect()
}

/// Empty text of the `#ghosts` table.
pub fn ghosts_empty(s: &Status) -> &'static str {
    if s.prefix.fixed.groups.is_empty() {
        "No request seen since the daemon started."
    } else {
        "Every tool in the definitions was called."
    }
}

/// Text with monospace runs: `parts` are `(text, is_mono)` pieces, joined in order. Wraps like
/// one paragraph (the page's `<span class="mono">` inside a note).
pub fn mixed_text<S: AsRef<str>>(parts: impl IntoIterator<Item = (S, bool)>, mono: &SharedString) -> StyledText {
    let mut text = String::new();
    let mut overrides = Vec::new();
    for (part, is_mono) in parts {
        let start = text.len();
        text.push_str(part.as_ref());
        if is_mono && text.len() > start {
            overrides.push((start..text.len(), mono.clone()));
        }
    }
    StyledText::new(text).with_font_family_overrides(overrides)
}

/// A pane's `.note` line: dim, small, padded.
pub fn note(content: impl IntoElement, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .px(theme::LG)
        .pb(theme::MD)
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(content)
        .into_any_element()
}

/// A right-aligned numeric cell (the column aligns it; this adds tabular figures).
pub fn num_cell(text: SharedString) -> AnyElement {
    div()
        .w_full()
        .truncate()
        .font_features(theme::tabular())
        .child(text)
        .into_any_element()
}

/// A single-line cell that truncates with an ellipsis and shows the whole value as a tooltip.
pub fn text_cell(id: impl Into<ElementId>, text: SharedString, mono: Option<&SharedString>) -> AnyElement {
    let tip = text.clone();
    div()
        .id(id)
        .w_full()
        .truncate()
        .when_some(mono, |el, family| el.font_family(family.clone()).text_size(theme::MONO))
        .when(!tip.is_empty(), |el| {
            el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .child(text)
        .into_any_element()
}

/// The empty row of a table: one dim line, like the page's `colspan` row.
pub fn empty_row(text: SharedString, p: &Palette) -> AnyElement {
    div()
        .size_full()
        .px(px(9.))
        .py(theme::SM)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

/// A `TableState` for a read-only table in server order: no selection, sorting or moving.
pub fn read_only_table<D: TableDelegate>(
    delegate: D,
    window: &mut Window,
    cx: &mut Context<TableState<D>>,
) -> TableState<D> {
    TableState::new(delegate, window, cx)
        .row_selectable(false)
        .col_selectable(false)
        .col_movable(false)
        .sortable(false)
}

/// Delegate of the "Fixed prefix" table.
#[derive(Default)]
pub struct GroupsTable {
    rows: Vec<GroupRow>,
    fit: Fit,
}

impl Fitted for GroupsTable {
    const COLS: &'static [Col] = &[
        Col::text("group", "Group", 190., 2.),
        Col::number("tools", "Tools", 64.),
        Col::number("tokens", "Tokens per request", 140.),
        Col::text("share", "Share", 110., 2.),
        Col::text("config", "Configuration entry", 190., 3.),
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

impl TableDelegate for GroupsTable {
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
            0 => h_flex()
                .w_full()
                .gap(px(6.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(row_ix == 0, |el| el.font_weight(FontWeight::MEDIUM))
                        .child(row.group.clone()),
                )
                .when(row.mcp, |el| el.child(widgets::pill("MCP", Tone::Dim, &p)))
                .into_any_element(),
            1 => num_cell(row.tools.clone()),
            2 => num_cell(row.tokens.clone()),
            3 => share_cell(row.share as f32 / 1000., &p),
            _ => text_cell(("group-config", row_ix), row.config.clone(), Some(&theme::mono(cx))),
        })
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 if row.mcp => format!("{} MCP", row.group).into(),
            0 => row.group.clone(),
            1 => row.tools.clone(),
            2 => row.tokens.clone(),
            3 => format!("{}%", (row.share + 5) / 10).into(),
            _ => row.config.clone(),
        })
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// A share as a bar and a number.
fn share_cell(share: f32, p: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .gap(theme::SM)
        .child(
            div().flex_1().h(px(6.)).rounded_full().bg(p.muted).child(
                div()
                    .h_full()
                    .w(relative(share.clamp(0., 1.)))
                    .rounded_full()
                    .bg(p.accent),
            ),
        )
        .child(
            div()
                .flex_none()
                .w(px(34.))
                .text_right()
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(format!("{:.0}%", share * 100.)),
        )
        .into_any_element()
}

/// Delegate of the "Tools never called" table.
#[derive(Default)]
pub struct GhostsTable {
    rows: Vec<GhostRow>,
    empty: SharedString,
    fit: Fit,
}

impl Fitted for GhostsTable {
    const COLS: &'static [Col] = &[
        Col::text("tool", "Tool", 210., 3.),
        Col::text("group", "Group", 150., 1.),
        Col::number("tokens", "Tokens per request", 140.),
        Col::number("requests", "Requests seen", 112.),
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

impl TableDelegate for GhostsTable {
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
        let mono = theme::mono(cx);
        middle(match col_ix {
            0 => text_cell(("ghost-name", row_ix), row.name.clone(), Some(&mono)),
            1 => text_cell(("ghost-group", row_ix), row.group.clone(), None),
            2 => num_cell(row.tokens.clone()),
            _ => num_cell(row.requests_seen.clone()),
        })
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => row.name.clone(),
            1 => row.group.clone(),
            2 => row.tokens.clone(),
            _ => row.requests_seen.clone(),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        empty_row(self.empty.clone(), &theme::palette(cx))
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

/// Cache view.
pub struct CacheView {
    state: Entity<AppState>,
    /// The snapshot the tables were built from.
    seen: Option<Arc<Status>>,
    groups: Entity<TableState<GroupsTable>>,
    ghosts: Entity<TableState<GhostsTable>>,
    /// Row counts last logged (groups, never-called tools).
    logged: Option<(usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl CacheView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let groups = cx.new(|cx| read_only_table(GroupsTable::default(), window, cx));
        let ghosts = cx.new(|cx| read_only_table(GhostsTable::default(), window, cx));
        let subscriptions = vec![cx.observe(&state, |this: &mut Self, _, cx| {
            if this.sync(cx) {
                cx.notify();
            }
        })];
        let mut this = Self {
            state,
            seen: None,
            groups,
            ghosts,
            logged: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// Rebuilds the rows from a new status snapshot. True when the snapshot was new.
    fn sync(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(status) = self.state.read(cx).status.clone() else {
            return false;
        };
        if self.seen.as_ref().is_some_and(|seen| Arc::ptr_eq(seen, &status)) {
            return false;
        }
        self.seen = Some(status.clone());
        let groups = group_rows(&status);
        let ghosts = ghost_rows(&status);
        let empty = SharedString::from(ghosts_empty(&status));
        let counts = (groups.len() - 1, ghosts.len());
        self.groups.update(cx, |table, cx| {
            if table.delegate().rows != groups {
                table.delegate_mut().rows = groups;
                cx.notify();
            }
        });
        self.ghosts.update(cx, |table, cx| {
            let delegate = table.delegate();
            if delegate.rows != ghosts || delegate.empty != empty {
                let delegate = table.delegate_mut();
                delegate.rows = ghosts;
                delegate.empty = empty;
                cx.notify();
            }
        });
        if self.logged != Some(counts) {
            self.logged = Some(counts);
            info!(
                "cache tab: {} tool groups (+ instructions row), {} tools never called shown of {}",
                counts.0,
                counts.1,
                status.ghost_tools.len()
            );
        }
        true
    }
}

impl Render for CacheView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(status) = self.seen.clone() else {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus shows the fixed prefix as soon as the proxy answers.",
                &p,
            );
        };
        let pair = sheet::Pair::tables::<GroupsTable, GhostsTable>(window, cx);
        let most = sheet::rows_that_fit(window, ROW, ABOVE_TABLES);
        sheet::fit(&self.groups, pair.first(), most, cx);
        sheet::fit(&self.ghosts, pair.second(), most, cx);
        let mono = theme::mono(cx);
        let prefix = widgets::pane(&p)
            .child(widgets::section_header("Fixed prefix", None, &p))
            .child(note(mixed_text(PREFIX_NOTE, &mono), &p))
            .child(sheet::table_box("cache-groups-all", &self.groups, ROW, cx));
        let (shown, all) = (ghost_rows(&status).len(), status.ghost_tools.len());
        let count = (shown < all).then(|| {
            div()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(format!("the first {shown} of {all}"))
                .into_any_element()
        });
        let ghosts = widgets::pane(&p)
            .child(widgets::section_header("Tools never called", count, &p))
            .child(note(GHOSTS_NOTE, &p))
            .child(sheet::table_box("cache-ghosts-all", &self.ghosts, ROW, cx));
        sheet::sheet(
            "cache-page",
            [
                sheet::facts(fact_row(&status), &p),
                pair.show(prefix.into_any_element(), ghosts.into_any_element()),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::{FixedPrefix, GhostTool, Prefix, ToolGroup};

    fn status(groups: Vec<ToolGroup>, ghosts: usize) -> Status {
        Status {
            prefix: Prefix {
                fixed: FixedPrefix {
                    instructions_tokens: 12_345,
                    tool_tokens: 0,
                    groups,
                },
                ..Default::default()
            },
            ghost_tools: (0..ghosts)
                .map(|i| GhostTool {
                    name: format!("tool_{i}"),
                    group: "local_graph".into(),
                    mcp: true,
                    tokens: 1_200 + i as i64,
                    requests_seen: 3,
                    config: "[mcp_servers.local_graph]".into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn groups_start_with_the_instructions_row() {
        let s = status(
            vec![ToolGroup {
                group: "local_graph".into(),
                mcp: true,
                tools: 7,
                tokens: 4_321,
                requests_seen: 2,
                config: "[mcp_servers.local_graph]".into(),
            }],
            0,
        );
        let rows = group_rows(&s);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].group, "Instructions");
        assert_eq!(rows[0].tools, "");
        assert_eq!(rows[0].tokens, "12,345");
        assert_eq!(rows[0].config, "");
        assert!(!rows[0].mcp);
        assert_eq!(rows[1].tools, "7");
        assert_eq!(rows[1].tokens, "4,321");
        assert!(rows[1].mcp);
        assert_eq!(rows[1].config, "[mcp_servers.local_graph]");
        assert_eq!(rows[0].share + rows[1].share, 999, "thousandths, rounded down");
    }

    #[test]
    fn ghosts_are_cut_at_fifty_and_explain_why_empty() {
        let s = status(Vec::new(), 75);
        let rows = ghost_rows(&s);
        assert_eq!(rows.len(), GHOSTS_SHOWN);
        assert_eq!(rows[0].tokens, "1,200");
        assert_eq!(rows[0].requests_seen, "3");
        assert_eq!(ghosts_empty(&s), "No request seen since the daemon started.");
        let with_groups = status(
            vec![ToolGroup {
                group: "shell".into(),
                ..Default::default()
            }],
            0,
        );
        assert_eq!(ghosts_empty(&with_groups), "Every tool in the definitions was called.");
    }

    #[test]
    fn prefix_note_reads_like_the_page() {
        let text: String = PREFIX_NOTE.iter().map(|(part, _)| *part).collect();
        assert_eq!(
            text,
            "What Codex sends at the start of every request, by tool group, since the daemon started. Report only: \
             Argus never changes tool definitions or your configuration. To drop a server you do not use, remove \
             its [mcp_servers.<name>] entry from ~/.codex/config.toml."
        );
    }
}

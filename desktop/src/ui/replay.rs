//! Replay page: replays the last 30 days of Codex sessions through every rule (`POST discover`,
//! body `{}`), in memory on the daemon; nothing is stored.
//!
//! Spec: `.notes/map_web-ui.md` §4.6. Before the first replay the page says in its middle what
//! the button does. The results are the numbers of the web page's summary line on top and its
//! three tables under them. They stay until the next replay (switching sections keeps them); the
//! status poll never touches them. The "by rule" table is sorted by tokens, largest first, like
//! the page; its headers also sort on click. The tables hold at most 25 rows of what the daemon
//! sends, and their rows are built once, when it answers.

use std::cmp::Reverse;
use std::marker::PhantomData;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::spinner::Spinner;
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};

use crate::api::models::{CommandFamily, CorrectedCommand, Discover};
use crate::api::{self, DEFAULT_DAEMON};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache::{self, note};
use crate::ui::parts;
use crate::ui::prompts::{api_error_kind, api_error_text};
use crate::ui::rules::{ROW, content_width};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, Pair, middle};
use crate::ui::widgets::{self, UNKNOWN, counted, n, pct};

/// What the button does, verbatim.
pub const NOTE: &str =
    "Runs every rule over the tool outputs of your Codex sessions of the last 30 days, in memory. Nothing is stored.";
/// Rows the page shows of the families and of the corrected commands.
pub const MAX_ROWS: usize = 25;

/// What the page has over and under its first tables: the header, the numbers, the button, the
/// head of a card.
const ABOVE_TABLES: f32 = 350.;
/// Widest the words in the middle of an empty page get.
const MIDDLE_WIDTH: gpui::Pixels = px(400.);

/// One number over the tables: its label, the number, and a quiet note.
type Number = (&'static str, String, String);

/// A part of the replayed tokens in words; nothing when there were none.
fn part(tokens: i64, all: i64) -> String {
    match pct(tokens, all) {
        _ if all <= 0 => String::new(),
        rounded if rounded == "0%" && tokens > 0 => "under 1% of the tokens".into(),
        rounded => format!("{rounded} of the tokens"),
    }
}

/// The numbers over the tables. Without a session there is no usual number of requests.
fn numbers(d: &Discover) -> [Number; 5] {
    let removed: i64 = d.by_rule.values().sum();
    let (requests, most) = if d.requests.max > 0 {
        (
            n(d.requests.median),
            format!("in a usual session, max {}", n(d.requests.max)),
        )
    } else {
        (UNKNOWN.into(), String::new())
    };
    let sessions = if d.unreadable > 0 {
        format!("{} more not readable", n(d.unreadable))
    } else {
        format!("in the last {}", counted(d.days, "day"))
    };
    [
        ("Sessions", n(d.files), sessions),
        ("Tool outputs", n(d.outputs), counted(d.output_tokens, "token")),
        ("Would be removed", n(removed), part(removed, d.output_tokens)),
        (
            "No rule fits",
            n(d.unrecognised_tokens),
            part(d.unrecognised_tokens, d.output_tokens),
        ),
        ("Requests", requests, most),
    ]
}

/// The words over the families: how they are sorted, how many of them are shown, and what ran
/// in scripts.
fn families_note(d: &Discover) -> String {
    let all = d.families.len();
    let mut text = if all > MAX_ROWS {
        format!("The {MAX_ROWS} with the largest output, of {}.", n(all))
    } else {
        "Largest output first.".to_string()
    };
    let scripts = &d.scripts;
    if scripts.scripts > 0 {
        text.push_str(&format!(
            " Codex ran {} in code mode, {} of them with a single command.",
            counted(scripts.scripts, "script"),
            n(scripts.single_exec)
        ));
    }
    text
}

/// The words over the corrected commands.
fn corrected_note(d: &Discover) -> String {
    let all = d.corrected.len();
    let mut text = "The wrong one was refused, the right one worked.".to_string();
    if all > MAX_ROWS {
        text.push_str(&format!(" The {MAX_ROWS} most frequent of {}.", n(all)));
    }
    text
}

/// What the "by rule" table is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleSort {
    /// The page's order: tokens, largest first (ties keep the daemon's order).
    TokensDesc,
    TokensAsc,
    RuleAsc,
    RuleDesc,
}

impl RuleSort {
    /// The next order after a click on the Rule (`rule == true`) or Tokens header.
    pub fn clicked(self, rule: bool) -> Self {
        match (rule, self) {
            (true, Self::RuleAsc) => Self::RuleDesc,
            (true, _) => Self::RuleAsc,
            (false, Self::TokensDesc) => Self::TokensAsc,
            (false, _) => Self::TokensDesc,
        }
    }
}

/// The rules sorted by `sort`. The daemon sends them by name; ties stay in that order.
pub fn sorted_rules(mut rules: Vec<(String, i64)>, sort: RuleSort) -> Vec<(String, i64)> {
    rules.sort_by(|a, b| a.0.cmp(&b.0));
    match sort {
        RuleSort::TokensDesc => rules.sort_by_key(|r| Reverse(r.1)),
        RuleSort::TokensAsc => rules.sort_by_key(|r| r.1),
        RuleSort::RuleAsc => {}
        RuleSort::RuleDesc => rules.reverse(),
    }
    rules
}

/// "Rules would remove" of a family: the sum over its rules.
pub fn family_removed(f: &CommandFamily) -> i64 {
    f.by_rule.values().sum()
}

/// One family row: Family, Outputs, Tokens, Rules would remove, No rule fits.
pub fn family_cells(f: &CommandFamily) -> [String; 5] {
    [
        f.family.clone(),
        n(f.outputs),
        n(f.output_tokens),
        n(family_removed(f)),
        n(f.unrecognised_tokens),
    ]
}

/// One corrected-command row: Wrong, Right, The program said, Times.
pub fn corrected_cells(c: &CorrectedCommand) -> [String; 4] {
    [c.wrong.clone(), c.right.clone(), c.class.clone(), n(c.count)]
}

/// One row of the rules table, formatted: Rule, Tokens, and its part of what all rules remove.
fn rule_cells(rule: &str, tokens: i64, all: i64) -> [String; 3] {
    [rule.to_string(), n(tokens), pct(tokens, all)]
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// A cell of one line: a number, or words with all of them in the tooltip.
fn text_cell(id: (&'static str, usize), col: &Col, text: SharedString, mono: bool, cx: &App) -> AnyElement {
    if col.number {
        return middle(cache::num_cell(text));
    }
    let family = theme::mono(cx);
    middle(cache::text_cell(id, text, mono.then_some(&family)))
}

/// The table of the rules; a click on a header sorts it.
struct RulesTable {
    /// The daemon's answer, sorted by `sort`.
    rules: Vec<(String, i64)>,
    rows: Vec<[SharedString; 3]>,
    sort: RuleSort,
    fit: Fit,
}

impl RulesTable {
    fn new() -> Self {
        Self {
            rules: Vec::new(),
            rows: Vec::new(),
            sort: RuleSort::TokensDesc,
            fit: Fit::default(),
        }
    }

    /// Takes the rules of a replay, or sorts those it has again.
    fn show(&mut self, rules: Vec<(String, i64)>, sort: RuleSort) {
        let all = rules.iter().map(|(_, tokens)| tokens).sum();
        self.rules = sorted_rules(rules, sort);
        self.sort = sort;
        self.rows = self
            .rules
            .iter()
            .map(|(rule, tokens)| rule_cells(rule, *tokens, all).map(SharedString::from))
            .collect();
    }
}

impl Fitted for RulesTable {
    const COLS: &'static [Col] = &[
        Col::text("rule", "Rule", 130., 1.),
        Col::number("tokens", "Tokens", 104.),
        Col::number("share", "Share", 64.),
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

impl TableDelegate for RulesTable {
    fn columns_count(&self, _: &App) -> usize {
        Self::COLS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.fit.rows(self.rows.len())
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        sheet::column::<Self>(&self.fit, col_ix)
    }

    /// The name with its sort arrow. The share sorts like the tokens it is made of.
    fn render_th(&mut self, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let p = theme::palette(cx);
        let rule = col_ix == 0;
        let down = match (col_ix, self.sort) {
            (0, RuleSort::RuleAsc) | (1, RuleSort::TokensAsc) => Some(false),
            (0, RuleSort::RuleDesc) | (1, RuleSort::TokensDesc) => Some(true),
            _ => None,
        };
        h_flex()
            .id(("replay-sort", col_ix))
            .w_full()
            .gap(theme::XS)
            .cursor_pointer()
            .when(!rule, |el| el.justify_end())
            .hover(move |s| s.text_color(p.ink))
            .on_click(cx.listener(move |table, _, _, cx| {
                let delegate = table.delegate_mut();
                let rules = std::mem::take(&mut delegate.rules);
                delegate.show(rules, delegate.sort.clicked(rule));
                cx.notify();
            }))
            .child(Self::COLS[col_ix].name)
            .children(down.map(|down| {
                Icon::new(if down { IconName::ArrowDown } else { IconName::ArrowUp })
                    .size(theme::LABEL)
                    .text_color(p.dim)
            }))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        match self.rows.get(row_ix) {
            Some(row) => text_cell(
                ("replay-rule", row_ix),
                &Self::COLS[col_ix],
                row[col_ix].clone(),
                true,
                cx,
            ),
            None => div().into_any_element(),
        }
    }

    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row_ix)?.get(col_ix).cloned()
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row("No rule would change anything.".into(), &theme::palette(cx))
    }
}

/// What a table in the daemon's order shows.
trait Report: 'static {
    const COLS: &'static [Col];
    /// Columns in monospace: names and commands.
    const MONO: &'static [usize];
    /// Its line without rows.
    const EMPTY: &'static str;
}

/// The command families.
struct Families;

impl Report for Families {
    const COLS: &'static [Col] = &[
        Col::text("family", "Family", 130., 1.),
        Col::number("outputs", "Outputs", 76.),
        Col::number("tokens", "Tokens", 96.),
        Col::number("removed", "Rules would remove", 156.),
        Col::number("none", "No rule fits", 112.),
    ];
    const MONO: &'static [usize] = &[0];
    const EMPTY: &'static str = "No tool output found.";
}

/// The commands that worked after a usage error.
struct Corrected;

impl Report for Corrected {
    const COLS: &'static [Col] = &[
        Col::text("wrong", "Wrong", 210., 3.),
        Col::text("right", "Right", 210., 3.),
        Col::text("said", "The program said", 180., 1.),
        Col::number("times", "Times", 64.),
    ];
    const MONO: &'static [usize] = &[0, 1];
    const EMPTY: &'static str = "None found.";
}

/// A table in the daemon's order.
struct ReportTable<R> {
    rows: Vec<Vec<SharedString>>,
    fit: Fit,
    _report: PhantomData<R>,
}

impl<R> Default for ReportTable<R> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            fit: Fit::default(),
            _report: PhantomData,
        }
    }
}

impl<R: Report> Fitted for ReportTable<R> {
    const COLS: &'static [Col] = R::COLS;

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

impl<R: Report> TableDelegate for ReportTable<R> {
    fn columns_count(&self, _: &App) -> usize {
        R::COLS.len()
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
        match self.rows.get(row_ix).and_then(|row| row.get(col_ix)) {
            Some(text) => {
                let col = &R::COLS[col_ix];
                text_cell((col.key, row_ix), col, text.clone(), R::MONO.contains(&col_ix), cx)
            }
            None => div().into_any_element(),
        }
    }

    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row_ix)?.get(col_ix).cloned()
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(R::EMPTY.into(), &theme::palette(cx))
    }
}

// ------------------------------------------------------------------------------------------
// View
// ------------------------------------------------------------------------------------------

/// The words of a finished replay; its rows are in the tables.
struct Results {
    numbers: [Number; 5],
    families_note: SharedString,
    corrected_note: SharedString,
}

/// Where the replay is.
enum Phase {
    /// Not run yet in this window.
    Idle,
    Reading,
    Done(Box<Results>),
    /// The daemon's error text.
    Failed(SharedString),
}

/// Replay view.
pub struct ReplayView {
    state: Entity<AppState>,
    phase: Phase,
    rules: Entity<TableState<RulesTable>>,
    families: Entity<TableState<ReportTable<Families>>>,
    corrected: Entity<TableState<ReportTable<Corrected>>>,
    _replay: Option<Task<()>>,
}

impl ReplayView {
    /// Entry point (see `ui/mod.rs`).
    ///
    /// The view does not observe the status: its results come only from the button. With
    /// `ARGUS_DESKTOP_SELFTEST=replay` it replays once after 2 s, but never against the default
    /// daemon address (that is the user's real proxy).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if std::env::var("ARGUS_DESKTOP_SELFTEST").is_ok_and(|v| v == "replay") {
            if state.read(cx).client().base() == DEFAULT_DAEMON {
                info!("self-test: replay skipped: it never posts to the default daemon address");
            } else {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    info!("self-test: replaying past sessions");
                    this.update_in(cx, |this, window, cx| this.replay(window, cx)).ok();
                })
                .detach();
            }
        }
        Self {
            state,
            phase: Phase::Idle,
            rules: cx.new(|cx| cache::read_only_table(RulesTable::new(), window, cx)),
            families: cx.new(|cx| cache::read_only_table(ReportTable::default(), window, cx)),
            corrected: cx.new(|cx| cache::read_only_table(ReportTable::default(), window, cx)),
            _replay: None,
        }
    }

    /// The button: `POST discover {}` (slow; the button is disabled until it answers).
    fn replay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Reading) {
            return;
        }
        self.phase = Phase::Reading;
        cx.notify();
        let started = Instant::now();
        let task = self.state.read(cx).call(cx, |client| {
            client.post_slow::<Discover>(api::DISCOVER, &serde_json::json!({}))
        });
        self._replay = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                let ms = started.elapsed().as_millis();
                match result {
                    Ok(d) => {
                        info!(
                            "replay: {} sessions, {} rules, {} families, {} corrected commands in {ms} ms",
                            d.files,
                            d.by_rule.len(),
                            d.families.len(),
                            d.corrected.len()
                        );
                        window.push_notification(
                            Notification::success(format!(
                                "Replayed {} of the last {}.",
                                counted(d.files, "session"),
                                counted(d.days, "day")
                            )),
                            cx,
                        );
                        this.phase = Phase::Done(Box::new(this.show(&d, cx)));
                    }
                    Err(error) => {
                        info!("replay failed in {ms} ms: {}", api_error_kind(&error));
                        let text = api_error_text(&error);
                        window.push_notification(Notification::error(text.clone()), cx);
                        this.phase = Phase::Failed(text.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Fills the tables with a report and returns its words. The rules keep the order the user
    /// chose for them.
    fn show(&mut self, d: &Discover, cx: &mut Context<Self>) -> Results {
        fn texts<const N: usize>(cells: [String; N]) -> Vec<SharedString> {
            cells.into_iter().map(SharedString::from).collect()
        }
        self.rules.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            let rules = d.by_rule.iter().map(|(rule, tokens)| (rule.clone(), *tokens)).collect();
            delegate.show(rules, delegate.sort);
            cx.notify();
        });
        self.families.update(cx, |table, cx| {
            let shown = d.families.iter().take(MAX_ROWS);
            table.delegate_mut().rows = shown.map(|f| texts(family_cells(f))).collect();
            cx.notify();
        });
        self.corrected.update(cx, |table, cx| {
            let shown = d.corrected.iter().take(MAX_ROWS);
            table.delegate_mut().rows = shown.map(|c| texts(corrected_cells(c))).collect();
            cx.notify();
        });
        Results {
            numbers: numbers(d),
            families_note: families_note(d).into(),
            corrected_note: corrected_note(d).into(),
        }
    }

    /// The button that starts a replay, busy while one runs.
    fn button(&self, cx: &mut Context<Self>) -> Button {
        let reading = matches!(self.phase, Phase::Reading);
        Button::new("replay-discover")
            .label("Replay past sessions")
            .small()
            .loading(reading)
            .disabled(reading)
            .on_click(cx.listener(|this, _, window, cx| this.replay(window, cx)))
    }

    fn results(&self, results: &Results, window: &Window, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let page = content_width(window, cx);
        let pair = Pair::tables::<RulesTable, ReportTable<Families>>(window, cx);
        let most = sheet::rows_that_fit(window, ROW, ABOVE_TABLES);
        sheet::fit(&self.rules, pair.first(), most, cx);
        sheet::fit(&self.families, pair.second(), most, cx);
        sheet::fit(&self.corrected, page, most, cx);

        let facts = results
            .numbers
            .iter()
            .map(|(label, value, note)| Fact::new(*label, value.clone()).note(note.clone()))
            .collect();
        let again = h_flex()
            .w_full()
            .flex_none()
            .gap(theme::LG)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(NOTE),
            )
            .child(div().flex_none().child(self.button(cx).outline()));
        let rules = card("By rule", "Tokens each rule would remove.".into(), p).child(sheet::table_box(
            "replay-rules-all",
            &self.rules,
            ROW,
            cx,
        ));
        let families = card("Command families", results.families_note.clone(), p).child(sheet::table_box(
            "replay-families-all",
            &self.families,
            ROW,
            cx,
        ));
        let corrected = card(
            "Commands corrected after a usage error",
            results.corrected_note.clone(),
            p,
        )
        .child(sheet::table_box("replay-corrected-all", &self.corrected, ROW, cx));
        sheet::sheet(
            "replay-page",
            [
                sheet::facts(facts, p),
                again.into_any_element(),
                pair.show(rules.into_any_element(), families.into_any_element()),
                corrected.into_any_element(),
            ],
        )
    }
}

/// A card as tall as its content: a name, a quiet sentence, and what is added to it.
fn card(title: &str, words: SharedString, p: &Palette) -> gpui::Div {
    widgets::pane(p)
        .w_full()
        .flex_none()
        .child(widgets::section_header(title, None, p))
        .child(note(words, p))
}

/// The page without results: what it has to say, in its middle and without a box.
fn in_the_middle(content: impl IntoElement) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .px(theme::XXL)
        .pb(theme::TITLEBAR)
        .child(div().w_full().max_w(MIDDLE_WIDTH).child(content))
        .into_any_element()
}

impl Render for ReplayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        match &self.phase {
            Phase::Idle => in_the_middle(parts::placeholder(
                Icon::new(IconName::RotateCw),
                "Nothing replayed yet",
                format!("{NOTE} The results stay here until the next replay."),
                Some(self.button(cx).primary().into_any_element()),
                &p,
            )),
            Phase::Reading => in_the_middle(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap(theme::MD)
                    .child(Spinner::new().color(p.dim))
                    .child(
                        div()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .child("Reading your sessions…"),
                    )
                    .child(self.button(cx).outline()),
            ),
            Phase::Failed(text) => in_the_middle(parts::placeholder(
                Icon::new(IconName::TriangleAlert),
                "The replay did not finish",
                text.clone(),
                Some(self.button(cx).outline().into_any_element()),
                &p,
            )),
            Phase::Done(results) => self.results(results, window, &p, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::api::models::{DiscoverRequests, DiscoverScripts, from_value};
    use crate::ui::prompts::check_columns;

    fn report() -> Discover {
        Discover {
            days: 30,
            files: 1234,
            unreadable: 2,
            outputs: 5600,
            output_tokens: 1_234_567,
            by_rule: BTreeMap::from([
                ("check".to_string(), 500),
                ("inert".to_string(), 9000),
                ("noise".to_string(), 500),
                ("skeleton".to_string(), 12),
            ]),
            unrecognised_tokens: 77,
            requests: DiscoverRequests {
                sessions: 10,
                total: 100,
                median: 12.5,
                max: 340,
            },
            scripts: DiscoverScripts {
                scripts: 9,
                single_exec: 4,
                several_exec: 5,
                unread: 1,
            },
            ..Default::default()
        }
    }

    #[test]
    fn numbers_say_what_the_web_page_sums_up() {
        let d = report();
        let found = numbers(&d);
        let values = found.clone().map(|(_, value, _)| value);
        assert_eq!(values, ["1,234", "5,600", "10,012", "77", "12.5"]);
        let notes = found.map(|(_, _, note)| note);
        assert_eq!(
            notes,
            [
                "2 more not readable",
                "1,234,567 tokens",
                "1% of the tokens",
                "under 1% of the tokens",
                "in a usual session, max 340"
            ]
        );
        // A report with missing parts reads as zeros, and what nobody counted as unknown.
        let empty: Discover = from_value(&serde_json::json!({}));
        let values = numbers(&empty).map(|(_, value, _)| value);
        assert_eq!(values, ["0", "0", "0", "0", UNKNOWN]);
        assert_eq!(numbers(&empty)[2].2, "", "no part of nothing");
    }

    #[test]
    fn cards_say_how_much_they_show() {
        let mut d = report();
        assert_eq!(
            families_note(&d),
            "Largest output first. Codex ran 9 scripts in code mode, 4 of them with a single command."
        );
        d.scripts = DiscoverScripts::default();
        d.families = vec![CommandFamily::default(); MAX_ROWS + 5];
        assert_eq!(families_note(&d), "The 25 with the largest output, of 30.");
        assert!(!corrected_note(&d).contains("25"));
        d.corrected = vec![CorrectedCommand::default(); MAX_ROWS + 1];
        assert!(corrected_note(&d).ends_with("The 25 most frequent of 26."));
    }

    #[test]
    fn rules_sort_by_tokens_largest_first_and_keep_ties_in_order() {
        let d = report();
        let rules: Vec<(String, i64)> = d.by_rule.into_iter().collect();
        let names = |sort| -> Vec<String> { sorted_rules(rules.clone(), sort).into_iter().map(|(k, _)| k).collect() };
        assert_eq!(names(RuleSort::TokensDesc), ["inert", "check", "noise", "skeleton"]);
        assert_eq!(names(RuleSort::TokensAsc), ["skeleton", "check", "noise", "inert"]);
        assert_eq!(names(RuleSort::RuleAsc), ["check", "inert", "noise", "skeleton"]);
        assert_eq!(names(RuleSort::RuleDesc), ["skeleton", "noise", "inert", "check"]);
        assert_eq!(RuleSort::TokensDesc.clicked(false), RuleSort::TokensAsc);
        assert_eq!(RuleSort::TokensAsc.clicked(false), RuleSort::TokensDesc);
        assert_eq!(RuleSort::TokensDesc.clicked(true), RuleSort::RuleAsc);
        assert_eq!(RuleSort::RuleAsc.clicked(true), RuleSort::RuleDesc);
        assert_eq!(RuleSort::RuleDesc.clicked(false), RuleSort::TokensDesc);
    }

    #[test]
    fn rules_are_sorted_again_with_their_shares() {
        let mut table = RulesTable::new();
        table.show(report().by_rule.into_iter().collect(), RuleSort::TokensDesc);
        assert_eq!(table.rows[0], ["inert", "9,000", "90%"]);
        let rules = std::mem::take(&mut table.rules);
        table.show(rules, RuleSort::TokensAsc);
        assert_eq!(table.rows[0], ["skeleton", "12", "0%"]);
        assert_eq!(table.rows.len(), 4);
        table.show(vec![("check".into(), 0)], RuleSort::TokensAsc);
        assert_eq!(table.rows[0], ["check", "0", UNKNOWN], "no part of nothing");
    }

    #[test]
    fn columns_take_the_width_and_keep_their_names_on_one_line() {
        for cols in [RulesTable::COLS, Families::COLS, Corrected::COLS] {
            check_columns(cols, 700.);
        }
    }

    #[test]
    fn family_and_corrected_rows() {
        let f = CommandFamily {
            family: "cargo test".into(),
            outputs: 1200,
            output_tokens: 450_000,
            by_rule: BTreeMap::from([("check".to_string(), 1000), ("noise".to_string(), 234)]),
            unrecognised_tokens: 5,
        };
        assert_eq!(family_cells(&f), ["cargo test", "1,200", "450,000", "1,234", "5"]);
        let c = CorrectedCommand {
            wrong: "rg -x".into(),
            right: "rg -e".into(),
            class: "unexpected argument".into(),
            count: 3,
        };
        assert_eq!(corrected_cells(&c), ["rg -x", "rg -e", "unexpected argument", "3"]);
    }
}

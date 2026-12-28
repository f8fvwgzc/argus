//! Prompts page: the newest prompt rewrites the proxy made (`status.prompts.recent`, newest
//! first, at most 100), with what they add up to on top; a click on a row opens the prompt sheet
//! with both texts in full.
//!
//! Spec: `.notes/map_web-ui.md` §4.7 (tab) and §5 B (prompt drawer): the same columns, cell texts
//! and empty text as the web page. Its long note stands in three short ones over the table. The
//! rows are rebuilt only when the prompt list in the status snapshot changes. Prompt text is
//! never logged.
//!
//! The bottom of this file holds small helpers other pages (Folders, Replay, Settings) share: the
//! web page's error text, a paragraph with monospace runs, the "copy" chip and a table cell in the
//! middle of its row.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledText,
    Subscription, TextRun, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::clipboard::Clipboard;
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};

use crate::api::ApiError;
use crate::api::models::{PromptRewrite, Prompts, Status};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache;
use crate::ui::overlay::{self, Side};
use crate::ui::projects::style::tilde;
use crate::ui::rules::{ROW, content_width};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, middle};
use crate::ui::widgets::{self, n, pct};

/// Where the page says the templates live when the daemon sends no folder (`pr.dir || …`).
pub const DEFAULT_PROMPTS_DIR: &str = "~/.argus/prompts";
/// Empty-table text, verbatim.
pub const EMPTY_TEXT: &str = "No request rewritten since Argus started. Type one in Codex.";
/// Empty-table text while the enhancer is switched off in Settings, verbatim.
pub const EMPTY_OFF_TEXT: &str = "No request rewritten since Argus started. Rewriting is off in Settings.";

/// The table's empty text: `on` is the enhancer's switch.
pub fn empty_text(on: bool) -> &'static str {
    if on { EMPTY_TEXT } else { EMPTY_OFF_TEXT }
}
/// The daemon keeps this many rewrites.
const KEPT: usize = 100;
/// What the page has over and under its table: the header, the numbers, the head of the card and
/// its three notes, next to each other or under each other.
const ABOVE_TABLE: f32 = 426.;
const ABOVE_TABLE_NARROW: f32 = 516.;
/// The three notes stand next to each other from this content width on.
const THREE_NOTES: f32 = 860.;
/// A tooltip shows at most this many characters of a prompt; the sheet has all of it.
const TIP_CHARS: usize = 400;

/// Text in pieces: `(text, monospace)`.
type Segments = Vec<(String, bool)>;

/// The first note while the enhancer is switched off in Settings.
pub const OFF_TEXT: &str = "Rewriting is off in Settings: what you type now is sent as you typed it. The rewrites below \
                            were made before and keep their text.";

/// The three notes over the table: what happens, what does not, and where to change it. `on`:
/// the enhancer's switch (`settings.enhance_prompts`).
pub fn notes(dir: &str, on: bool) -> [(&'static str, Segments); 3] {
    let dir = tilde(if dir.is_empty() { DEFAULT_PROMPTS_DIR } else { dir });
    let plain = |text: &str| (text.to_string(), false);
    let mono = |text: &str| (text.to_string(), true);
    [
        (
            "What happens",
            vec![plain(if on {
                "Every request you type is placed, word for word, into the template of its kind, on this machine, \
                 before it is sent. One of a single line loses words such as please and thanks first."
            } else {
                OFF_TEXT
            })],
        ),
        (
            "What is sent as typed",
            vec![plain(
                "Short replies (yes, go on) and pasted material over 6,000 characters.",
            )],
        ),
        (
            "Templates",
            vec![
                plain("Files you can edit, one for each kind: "),
                mono(&dir),
                plain(". Your text goes where "),
                mono("{request}"),
                plain(
                    " is. Kinds: git, debug, review, refactor, test, docs, api, performance, security, sql, diagram, \
                     cloud, architecture, research, feature, explain, general.",
                ),
            ],
        ),
    ]
}

/// One number over the table: its label, the number, and a quiet note.
type Number = (&'static str, String, String);

/// The numbers over the table. The daemon sends the texts and no token counts, so their length
/// is given in characters.
fn numbers(prompts: &Prompts) -> [Number; 5] {
    let recent = &prompts.recent;
    let count = recent.len();
    let length = |text: fn(&PromptRewrite) -> &str| -> (String, String) {
        if count == 0 {
            return (widgets::UNKNOWN.into(), String::new());
        }
        let all: usize = recent.iter().map(|p| text(p).chars().count()).sum();
        (n(all), format!("{} in each, on average", n(all / count)))
    };
    let (typed, typed_note) = length(|p| &p.original);
    let (sent, sent_note) = length(|p| &p.sent);
    let conversations: HashSet<&str> = recent
        .iter()
        .map(|p| p.conversation.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    let (conversations, conversations_note) = match conversations.len() {
        0 => (widgets::UNKNOWN.into(), String::new()),
        some => (n(some), "they were typed in".into()),
    };
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for prompt in recent.iter().filter(|p| !p.kind.is_empty()) {
        *kinds.entry(&prompt.kind).or_default() += 1;
    }
    // The largest count; of equal ones the first by name.
    let most = kinds
        .iter()
        .max_by_key(|(kind, count)| (**count, std::cmp::Reverse(**kind)));
    let (kind, kind_note) = match most {
        Some((kind, of)) => (kind.to_string(), format!("{} of the prompts", pct(*of, count))),
        None => (widgets::UNKNOWN.into(), String::new()),
    };
    [
        (
            "Prompts",
            n(count),
            if count < KEPT {
                "since Argus started".into()
            } else {
                "only the newest are kept".into()
            },
        ),
        ("Conversations", conversations, conversations_note),
        ("Characters typed", typed, typed_note),
        ("Characters sent", sent, sent_note),
        ("Most used kind", kind, kind_note),
    ]
}

/// HTML's whitespace collapsing in a one-line cell: runs of ASCII whitespace become one space,
/// leading and trailing whitespace go.
pub fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split([' ', '\t', '\n', '\r', '\u{c}']).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The "Sent" cell: `(p.sent || '').replace(/\n+/g, ' · ')`, then shown on one line.
pub fn sent_line(sent: &str) -> String {
    let mut replaced = String::with_capacity(sent.len() + 8);
    let mut in_newlines = false;
    for ch in sent.chars() {
        if ch == '\n' {
            if !in_newlines {
                replaced.push_str(" · ");
            }
            in_newlines = true;
        } else {
            in_newlines = false;
            replaced.push(ch);
        }
    }
    collapse_whitespace(&replaced)
}

/// One table row, display strings precomputed.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptRow {
    pub prompt: Arc<PromptRewrite>,
    pub when: SharedString,
    pub kind: SharedString,
    pub typed: SharedString,
    pub sent: SharedString,
    /// The beginning of both texts with their lines, for the tooltips.
    pub typed_tip: SharedString,
    pub sent_tip: SharedString,
}

/// The first [`TIP_CHARS`] characters of a text.
fn beginning(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(TIP_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", text[..end].trim_end()),
        None => text.to_string(),
    }
}

/// Rows of the table, in the daemon's order (newest first).
pub fn rows(prompts: &Prompts) -> Vec<PromptRow> {
    prompts
        .recent
        .iter()
        .map(|p| PromptRow {
            prompt: Arc::new(p.clone()),
            when: widgets::when(p.at).into(),
            kind: p.kind.clone().into(),
            typed: collapse_whitespace(&p.original).into(),
            sent: sent_line(&p.sent).into(),
            typed_tip: beginning(&p.original).into(),
            sent_tip: beginning(&p.sent).into(),
        })
        .collect()
}

/// `DataTable` delegate of the prompts table.
#[derive(Default)]
pub struct PromptTable {
    rows: Vec<PromptRow>,
    fit: Fit,
    /// The enhancer is switched off in Settings: the empty table says so.
    off: bool,
}

impl Fitted for PromptTable {
    const COLS: &'static [Col] = &[
        Col::text("when", "When", 176., 0.),
        Col::text("kind", "Kind", 104., 0.),
        Col::text("typed", "You typed", 180., 35.),
        Col::text("sent", "Sent to the model", 210., 45.),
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

/// One line of a prompt; its tooltip has more of it.
fn prompt_cell(id: (&'static str, usize), line: SharedString, tip: SharedString) -> AnyElement {
    middle(
        div()
            .id(id)
            .w_full()
            .truncate()
            .when(!tip.is_empty(), |el| el.tooltip(widgets::wide_tip(tip)))
            .child(line),
    )
}

impl TableDelegate for PromptTable {
    fn columns_count(&self, _: &App) -> usize {
        Self::COLS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.fit.rows(self.rows.len())
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        sheet::column::<Self>(&self.fit, col_ix)
            .resizable(false)
            .movable(false)
            .selectable(false)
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
        match col_ix {
            0 => middle(
                div()
                    .w_full()
                    .truncate()
                    .font_features(theme::tabular())
                    .text_color(p.dim)
                    .child(row.when.clone()),
            ),
            1 => middle(div().w_full().truncate().child(row.kind.clone())),
            2 => prompt_cell(("prompt-typed", row_ix), row.typed.clone(), row.typed_tip.clone()),
            _ => prompt_cell(("prompt-sent", row_ix), row.sent.clone(), row.sent_tip.clone()),
        }
    }

    fn render_tr(&mut self, row_ix: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> Stateful<Div> {
        let prompt = self.rows.get(row_ix).map(|row| row.prompt.clone());
        div().id(("prompt-row", row_ix)).when_some(prompt, |row, prompt| {
            // The table's own click handler selects the row; this one opens the sheet, so
            // only a click opens it (keyboard navigation just moves the selection).
            row.cursor_pointer()
                .on_click(move |_, window, cx| open_prompt_sheet(prompt.clone(), window, cx))
        })
    }

    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        Some(match col_ix {
            0 => row.when.clone(),
            1 => row.kind.clone(),
            2 => row.typed.clone(),
            _ => row.sent.clone(),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        cache::empty_row(empty_text(!self.off).into(), &theme::palette(cx))
    }
}

/// Opens the prompt sheet (the page's prompt drawer): title `Prompt (<kind>)`, both texts in
/// full, then the time.
pub fn open_prompt_sheet(prompt: Arc<PromptRewrite>, window: &mut Window, cx: &mut App) {
    window.open_sheet(cx, move |sheet, _, cx| {
        let p = theme::palette(cx);
        // As the session sheet: wide, and nothing over the table behind it.
        overlay::sheet(sheet, Side::Wide, cx)
            .title(overlay::sheet_title(format!("Prompt ({})", prompt.kind)))
            .child(
                v_flex()
                    .gap(theme::MD)
                    .text_size(theme::BODY)
                    .child(text_block("prompt-typed", "You typed", &prompt.original, &p, cx))
                    .child(text_block("prompt-sent", "Sent to the model", &prompt.sent, &p, cx))
                    .child(
                        div()
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(widgets::when(prompt.at)),
                    ),
            )
    });
}

/// A dim 12 px heading with a copy chip, over a wrapped monospace block (`pre.wrap.mono`).
fn text_block(id: &'static str, heading: &'static str, text: &str, p: &Palette, cx: &App) -> AnyElement {
    v_flex()
        .gap(theme::ICON_GAP)
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.dim)
                        .child(heading),
                )
                .child(copy_chip(id, text)),
        )
        .child(pre_block(text, p, cx))
        .into_any_element()
}

/// The page's `pre`: background tint, hairline border, radius 8, padding 9×11, monospace,
/// whitespace kept and long lines wrapped.
pub fn pre_block(text: &str, p: &Palette, cx: &App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(theme::LG)
        .py(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .bg(p.ink_alpha(0.04))
        .font_family(theme::mono(cx))
        .text_size(theme::MONO)
        .child(SharedString::from(text.to_string()))
}

// ------------------------------------------------------------------------------------------
// Helpers shared by the pages (Folders, Replay, Prompts, Settings)
// ------------------------------------------------------------------------------------------

/// The text the web page shows for a failed call: the daemon's `error` field, else the reason
/// the request failed (`j.error || r.statusText`).
pub fn api_error_text(error: &ApiError) -> String {
    match error {
        ApiError::Status { message, .. } | ApiError::Untrusted(message) => message.clone(),
        ApiError::BadAddress(why) | ApiError::Unreachable(why) => why.clone(),
        ApiError::Decode(_) => error.to_string(),
    }
}

/// A short description of a failure that is safe to log (no daemon text, which can hold paths).
pub fn api_error_kind(error: &ApiError) -> String {
    match error {
        ApiError::Status { status, .. } => format!("HTTP {status}"),
        ApiError::Untrusted(_) => "a folder is not trusted".into(),
        ApiError::BadAddress(_) => "bad daemon address".into(),
        ApiError::Unreachable(_) => "daemon unreachable".into(),
        ApiError::Decode(_) => "unexpected answer".into(),
    }
}

/// A wrapping paragraph whose segments are body text or monospace (`(text, mono)`), all in
/// `color`. The size comes from the parent element.
pub fn rich_text(segments: &[(String, bool)], color: Hsla, cx: &App) -> StyledText {
    let body = gpui::font(theme::FONT);
    let mono = gpui::font(theme::mono(cx));
    let mut text = String::new();
    let mut runs = Vec::with_capacity(segments.len());
    for (segment, is_mono) in segments.iter().filter(|(s, _)| !s.is_empty()) {
        text.push_str(segment);
        runs.push(TextRun {
            len: segment.len(),
            font: if *is_mono { mono.clone() } else { body.clone() },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    StyledText::new(text).with_runs(runs)
}

/// A small "copy to clipboard" button: 24 by 24, the least for a click (the library's own is 20).
pub fn copy_chip(id: impl Into<gpui::ElementId>, text: &str) -> AnyElement {
    Clipboard::new(id)
        .small()
        .value(SharedString::from(text.to_string()))
        .tooltip("Copy")
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// View
// ------------------------------------------------------------------------------------------

/// Prompts view.
pub struct PromptsView {
    state: Entity<AppState>,
    table: Entity<TableState<PromptTable>>,
    /// The status snapshot the table was built from (rebuilt only when it changes).
    shown: Option<Arc<Status>>,
    /// The numbers on top, of the same rows.
    numbers: Option<[Number; 5]>,
    _subscriptions: Vec<Subscription>,
}

impl PromptsView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| {
            TableState::new(PromptTable::default(), window, cx)
                .row_selectable(true)
                .sortable(false)
                .col_resizable(false)
                .col_movable(false)
                .col_selectable(false)
        });
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.sync(cx))];
        let mut this = Self {
            state,
            table,
            shown: None,
            numbers: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// Takes a new status snapshot; re-renders only when it is a different one.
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
        let first = self.shown.is_none();
        self.shown = status.clone();
        let new_rows = status.as_ref().map(|s| rows(&s.prompts)).unwrap_or_default();
        let changed = self.table.read(cx).delegate().rows != new_rows;
        if changed || first {
            info!("prompts: {} rewrites in the snapshot", new_rows.len());
        }
        if changed || first {
            self.numbers = status.as_ref().map(|s| numbers(&s.prompts));
        }
        if changed {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().rows = new_rows;
                table.clear_selection(cx);
                cx.notify();
            });
        }
        let off = status.as_ref().is_some_and(|s| !s.settings.enhancer_on());
        if self.table.read(cx).delegate().off != off {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().off = off;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// The notes over the table, next to each other when there is room.
    fn notes(&self, dir: &str, on: bool, wide: bool, p: &Palette, cx: &App) -> AnyElement {
        let notes = notes(dir, on).map(|(title, text)| {
            v_flex()
                .when(wide, |el| el.flex_1().flex_basis(px(0.)))
                .when(!wide, |el| el.w_full())
                .min_w_0()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().w_full().child(rich_text(&text, p.dim, cx)))
        });
        div()
            .w_full()
            .flex_none()
            .flex()
            .when(wide, |el| el.items_start().gap(theme::XXL))
            .when(!wide, |el| el.flex_col().gap(theme::SM))
            .px(theme::LG)
            .pb(theme::MD)
            .text_size(theme::CAPTION)
            .children(notes)
            .into_any_element()
    }
}

impl Render for PromptsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(status) = self.shown.clone() else {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus shows the prompt rewrites as soon as the proxy answers.",
                &p,
            );
        };
        let page = content_width(window, cx);
        let wide = page >= THREE_NOTES;
        let taken = if wide { ABOVE_TABLE } else { ABOVE_TABLE_NARROW };
        let most = sheet::rows_that_fit(window, ROW, taken);
        sheet::fit(&self.table, page, most, cx);
        let hint = (!status.prompts.recent.is_empty()).then(|| {
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child("click a row to see both texts in full")
                .into_any_element()
        });
        let facts = self
            .numbers
            .iter()
            .flatten()
            .map(|(label, value, note)| Fact::new(*label, value.clone()).note(note.clone()))
            .collect();
        let card = widgets::pane(&p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Prompts as sent", hint, &p))
            .child(self.notes(&status.prompts.dir, status.settings.enhancer_on(), wide, &p, cx))
            .child(sheet::table_box("prompts-all", &self.table, ROW, cx));
        sheet::sheet("prompts-page", [sheet::facts(facts, &p), card.into_any_element()])
    }
}

/// Checks the columns of a table in a card that is `least` px wide or more: they fit into the
/// narrowest one, take the width of a wide one, and their names stay on one line.
#[cfg(test)]
pub(crate) fn check_columns(cols: &[Col], least: f32) {
    // Two borders and the table's inset on both sides.
    const CHROME: f32 = 18.;
    for col in cols {
        let name = col.name.chars().count() as f32 * 7.5 + 20.;
        assert!(
            col.name.is_empty() || col.width >= name,
            "\u{201c}{}\u{201d} needs {name} px",
            col.name
        );
    }
    let narrow: f32 = sheet::spread(cols, least - CHROME).iter().sum();
    assert!(
        narrow <= least - CHROME,
        "{narrow} px of columns in a card of {least} px"
    );
    let wide: f32 = sheet::spread(cols, 1600. - CHROME).iter().sum();
    let room = 1600. - CHROME - wide;
    assert!(
        (0. ..=cols.len() as f32).contains(&room),
        "{room} px of 1600 are left empty"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(segments: &Segments) -> String {
        segments.iter().map(|(text, _)| text.as_str()).collect()
    }

    #[test]
    fn notes_say_what_the_web_page_says() {
        let [(_, happens), (_, as_typed), (_, templates)] = notes("", true);
        assert!(joined(&happens).contains("placed, word for word, into the template of its kind"));
        assert!(joined(&as_typed).contains("pasted material over 6,000 characters"));
        assert_eq!(
            joined(&templates),
            "Files you can edit, one for each kind: ~/.argus/prompts. Your text goes where {request} is. Kinds: git, \
             debug, review, refactor, test, docs, api, performance, security, sql, diagram, cloud, architecture, \
             research, feature, explain, general."
        );
        let mono: Vec<&str> = templates.iter().filter(|(_, m)| *m).map(|(s, _)| s.as_str()).collect();
        assert_eq!(mono, ["~/.argus/prompts", "{request}"]);
        let [_, _, (_, custom)] = notes("/data/prompts", true);
        assert_eq!(custom[1], ("/data/prompts".to_string(), true));
        // Switched off in Settings: the page says so, and the table keeps the rewrites made before.
        let [(_, off), _, (_, same)] = notes("", false);
        assert_eq!(joined(&off), OFF_TEXT);
        assert!(OFF_TEXT.contains("sent as you typed it"));
        assert_eq!(same, templates);
        // The empty table says why nothing new is rewritten, like the web page.
        assert_eq!(empty_text(true), EMPTY_TEXT);
        assert_eq!(empty_text(false), EMPTY_OFF_TEXT);
        assert!(EMPTY_OFF_TEXT.contains("Rewriting is off in Settings"));
    }

    #[test]
    fn numbers_add_up_the_texts() {
        let prompt = |kind: &str, conversation: &str, original: &str, sent: &str| PromptRewrite {
            at: 1,
            conversation: conversation.into(),
            kind: kind.into(),
            original: original.into(),
            sent: sent.into(),
        };
        let mut prompts = Prompts {
            dir: String::new(),
            recent: vec![
                prompt("git", "a", "äb", "12345"),
                prompt("debug", "a", "abcd", "1234567"),
                prompt("debug", "b", "abc", "123"),
            ],
        };
        let values = numbers(&prompts).map(|(_, value, _)| value);
        assert_eq!(values, ["3", "2", "9", "15", "debug"]);
        let found = numbers(&prompts).map(|(_, _, note)| note);
        assert_eq!(found[0], "since Argus started");
        assert_eq!(found[2], "3 in each, on average");
        assert_eq!(found[4], "67% of the prompts");
        // Of equally common kinds the first by name, so that the number does not jump.
        prompts.recent.pop();
        assert_eq!(numbers(&prompts)[4].1, "debug");
        // The daemon keeps no more than these.
        prompts.recent = vec![prompt("git", "", "a", "b"); KEPT];
        assert_eq!(numbers(&prompts)[0].2, "only the newest are kept");
        assert_eq!(numbers(&prompts)[1].1, widgets::UNKNOWN);
        // Nothing rewritten yet: no length and no kind.
        let none = numbers(&Prompts::default()).map(|(_, value, _)| value);
        assert_eq!(none, ["0", "–", "–", "–", "–"]);
    }

    #[test]
    fn a_tooltip_has_the_beginning_of_a_long_prompt() {
        assert_eq!(beginning(" short\ntext\n"), "short\ntext");
        let long = "ü".repeat(TIP_CHARS + 1);
        let tip = beginning(&long);
        assert_eq!(tip.chars().count(), TIP_CHARS + 1);
        assert!(tip.ends_with('…'));
    }

    #[test]
    fn cells_are_one_line_like_the_page() {
        assert_eq!(collapse_whitespace("  fix\n\nthe   bug\t now "), "fix the bug now");
        assert_eq!(sent_line("a\nb"), "a · b");
        assert_eq!(sent_line("a\n\n\nb"), "a · b");
        assert_eq!(sent_line("a\n \nb"), "a · · b");
        assert_eq!(sent_line("\nlead"), "· lead");
        assert_eq!(sent_line(""), "");
    }

    #[test]
    fn rows_keep_order_and_format() {
        let prompts = Prompts {
            dir: String::new(),
            recent: vec![
                PromptRewrite {
                    at: 0,
                    conversation: "c".into(),
                    kind: "debug".into(),
                    original: "why\nfails".into(),
                    sent: "Task:\nwhy fails".into(),
                },
                PromptRewrite {
                    kind: "git".into(),
                    ..Default::default()
                },
            ],
        };
        let rows = rows(&prompts);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].when.as_ref(), "\u{2013}");
        assert_eq!(rows[0].kind.as_ref(), "debug");
        assert_eq!(rows[0].typed.as_ref(), "why fails");
        assert_eq!(rows[0].sent.as_ref(), "Task: · why fails");
        assert_eq!(rows[0].prompt.original, "why\nfails");
        assert_eq!(rows[1].kind.as_ref(), "git");
    }

    #[test]
    fn the_two_texts_take_the_width() {
        check_columns(PromptTable::COLS, 700.);
        let widths = sheet::spread(PromptTable::COLS, 1600.);
        assert_eq!(widths[..2], [176., 104.]);
        let (typed, sent) = (widths[2] - 180., widths[3] - 210.);
        assert!((typed / sent - 35. / 45.).abs() < 0.01, "shared 35 to 45 like the page");
    }

    #[test]
    fn error_text_is_the_daemons_message() {
        let error = ApiError::Status {
            status: 400,
            message: "no agent home folder is configured".into(),
        };
        assert_eq!(api_error_text(&error), "no agent home folder is configured");
        assert_eq!(api_error_kind(&error), "HTTP 400");
        assert_eq!(
            api_error_text(&ApiError::Unreachable("cannot reach".into())),
            "cannot reach"
        );
    }
}

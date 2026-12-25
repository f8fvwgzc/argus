//! Session and prompt drawer, shown as a right-side `Sheet` (`window.open_sheet`) by the
//! Sessions and Prompts views.
//!
//! Spec: `.notes/map_web-ui.md` §5, ported from `openSession` and the prompts row click of
//! `crates/argus-proxy/src/ui.html`:
//!
//! - **Session:** its name, or "(no typed message)"; a key/value table with the
//!   keys of [`LABELS`] first (in that order), then every other key of the row in the daemon's
//!   JSON order (hence `serde_json` with `preserve_order`); then "Requests", fetched once from
//!   `GET sessions/<id>/requests`, whose columns are the non-object keys of the first trace.
//! - **Prompt:** title `Prompt (<kind>)`, "You typed", "Sent to the model", and the time.
//! - Like the page it is a snapshot (the 3 s refresh does not touch it), it has no backdrop (the
//!   table behind stays clickable) and Escape or the close button closes it.
//! - Every open makes a new [`DrawerView`]: the previous one, and its in-flight trace fetch, are
//!   dropped with the old sheet. A late answer is also checked against the session id.
//!
//! Entry points for other views: [`open_session`] and [`open_prompt`].

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_component::{Sizable as _, Size, WindowExt as _, v_flex};
use serde_json::{Map, Value};

use crate::api::models::{PromptRewrite, Withheld, from_value};
use crate::api::{self, ApiError};
use crate::log::{debug, info};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::widgets::{self, UNKNOWN, counted, n, pct, rate, when};

/// Width of the sheet: the page's `min(620px, 100vw)` (the sheet can be resized).
pub const SHEET_WIDTH: f32 = 620.;
/// Title of a session whose task is empty.
pub const NO_TYPED_MESSAGE: &str = "(no typed message)";
/// Height of one row of the request trace table.
const TRACE_ROW: f32 = 30.;
/// The trace table never grows taller than this; it scrolls (and is virtualised) inside.
const TRACE_MAX_HEIGHT: f32 = 420.;

/// The page's `LABELS`: these keys come first, in this order, with these labels.
pub const LABELS: [(&str, &str); 18] = [
    ("id", "Conversation"),
    ("task", "Task"),
    ("model", "Model"),
    ("repo", "Folder"),
    ("mode", "Mode"),
    ("requests", "Requests"),
    ("mean_input_tokens", "Input per request"),
    ("input_tokens", "Input tokens"),
    ("cached_input_tokens", "Cached input tokens"),
    ("output_tokens", "Output tokens"),
    ("reasoning_tokens", "Thinking tokens"),
    (WITHHELD, "Earlier thinking left out by OpenAI"),
    ("removed_tokens_sent", "Kept out (all requests)"),
    ("added_tokens_sent", "Added (all requests)"),
    ("net_tokens", "Net"),
    ("net_share", "Net share"),
    ("started_at", "Started"),
    ("finished_at", "Last request"),
];

/// The key of what OpenAI took out of the requests; only on a session where it did.
const WITHHELD: &str = "withheld_reasoning";
/// Its one reason that costs nothing: a model may use only the thinking of the turn it is in.
const NEW_TURN: &str = "turn_boundary";

// ------------------------------------------------------------------------------------------
// Text (pure functions, unit-tested)
// ------------------------------------------------------------------------------------------

/// The name of a session, or that nothing was typed in it.
pub fn task_title(task: &str) -> String {
    let name = widgets::task_name(task);
    if name.is_empty() { NO_TYPED_MESSAGE.into() } else { name }
}

/// One line of the session's key/value table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvRow {
    pub label: String,
    pub value: String,
    /// `typeof value === 'number'`: right-aligned, tabular.
    pub numeric: bool,
    /// Objects and arrays: printed as JSON in monospace.
    pub mono: bool,
    /// Dim, under the value.
    pub note: Option<String>,
}

/// `LABELS[k] || k.replace(/_/g, ' ')`.
pub fn kv_label(key: &str) -> String {
    LABELS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or_else(|| key.replace('_', " "), |(_, label)| (*label).to_string())
}

/// The page's `kvValue(k, v)`.
pub fn kv_value(key: &str, value: &Value) -> String {
    match value {
        Value::Null => UNKNOWN.into(),
        Value::String(s) if s.is_empty() => UNKNOWN.into(),
        _ if key.ends_with("_at") => match js_number(value) {
            // `new Date(NaN).toLocaleString()` of a truthy value that is not a number.
            t if t.is_nan() => "Invalid Date".into(),
            t => when(t),
        },
        _ if key == "net_share" => rate(Some(js_number(value))),
        Value::Number(_) => n(js_number(value)),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        Value::String(s) if key == "task" => widgets::clean_task(s),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
    }
}

/// `Number(v)` for the values `when` and `rate` receive.
fn js_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) if s.trim().is_empty() => 0.0,
        Value::String(s) => s.trim().parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

/// "31% of the output" of the thinking in a row, once there is an output.
fn thinking_share(row: &Map<String, Value>) -> Option<String> {
    let count = |key: &str| row.get(key).and_then(Value::as_i64).unwrap_or(0);
    let output = count("output_tokens");
    (output > 0).then(|| format!("{} of the output", pct(count("reasoning_tokens"), output)))
}

/// Why OpenAI left out thinking, and what follows from it.
pub fn withheld_note(withheld: &Withheld) -> String {
    let mut sentences: Vec<String> = withheld
        .reasons
        .iter()
        .map(|(id, times)| {
            let why = match id.as_str() {
                "prefix_mismatch" => "The conversation before it had changed".to_string(),
                "model_mismatch" => "Another model had written it".into(),
                NEW_TURN => "A new turn had begun, which is normal".into(),
                other => format!("OpenAI's reason: {}", other.replace('_', " ")),
            };
            match withheld.reasons.len() {
                1 => format!("{why}."),
                _ => format!("{why} ({}).", n(*times)),
            }
        })
        .collect();
    if withheld.reasons.is_empty() || withheld.reasons.keys().any(|id| id != NEW_TURN) {
        sentences.push("The model has to think again about what is left out.".into());
    }
    sentences.join(" ")
}

/// The key/value rows of a session, in the page's order: the [`LABELS`] keys present, then the
/// other keys in JSON order.
pub fn kv_rows(row: &Map<String, Value>) -> Vec<KvRow> {
    let first = LABELS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| row.get(*k).is_some_and(|value| *k != WITHHELD || value.is_object()));
    let rest = row
        .keys()
        .map(String::as_str)
        .filter(|k| !LABELS.iter().any(|(label_key, _)| label_key == k));
    first
        .chain(rest)
        .map(|key| {
            let value = &row[key];
            let withheld = (key == WITHHELD).then(|| from_value::<Withheld>(value));
            KvRow {
                label: kv_label(key),
                value: match &withheld {
                    Some(withheld) => counted(withheld.items, "time"),
                    None => kv_value(key, value),
                },
                numeric: value.is_number(),
                mono: matches!(value, Value::Object(_) | Value::Array(_))
                    && withheld.is_none()
                    && !key.ends_with("_at")
                    && key != "net_share",
                note: match key {
                    "reasoning_tokens" => thinking_share(row),
                    _ => withheld.as_ref().map(withheld_note),
                },
            }
        })
        .collect()
}

/// One cell of the request trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceCell {
    pub text: String,
    pub numeric: bool,
}

/// The trace table: headers (key with every `_` replaced by a space) and rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<TraceCell>>,
}

/// What the "Requests" part shows for a `sessions/<id>/requests` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trace {
    /// `No request trace is kept for this conversation.`
    Empty,
    Table(TraceTable),
}

/// Text shown when a conversation has no trace.
pub const NO_TRACE: &str = "No request trace is kept for this conversation.";

/// Builds the trace table like the page: the columns are the keys of the first request whose
/// value is not an object (arrays and `null` count as objects); numbers use `n()`.
pub fn trace_table(answer: &Value) -> Trace {
    let list: &[Value] = answer
        .get("requests")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let Some(Value::Object(first)) = list.first() else {
        return Trace::Empty;
    };
    let keys: Vec<&String> = first
        .iter()
        .filter(|(_, v)| !matches!(v, Value::Object(_) | Value::Array(_) | Value::Null))
        .map(|(k, _)| k)
        .collect();
    let rows = list
        .iter()
        .map(|request| {
            keys.iter()
                .map(|key| match request.get(key.as_str()) {
                    Some(Value::Number(number)) => TraceCell {
                        text: n(number.as_f64().unwrap_or(f64::NAN)),
                        numeric: true,
                    },
                    // `esc(undefined)` and `esc(null)` are empty.
                    None | Some(Value::Null) => TraceCell {
                        text: String::new(),
                        numeric: false,
                    },
                    Some(Value::String(s)) => TraceCell {
                        text: s.clone(),
                        numeric: false,
                    },
                    Some(other) => TraceCell {
                        text: other.to_string(),
                        numeric: false,
                    },
                })
                .collect()
        })
        .collect();
    Trace::Table(TraceTable {
        headers: keys.iter().map(|k| k.replace('_', " ")).collect(),
        rows,
    })
}

/// The message the page shows for a failed call: the daemon's `error` text when it sent one.
pub fn api_message(error: &ApiError) -> String {
    match error {
        ApiError::Status { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

// ------------------------------------------------------------------------------------------
// Opening
// ------------------------------------------------------------------------------------------

/// Opens the drawer on one row of `status.sessions` (the raw JSON object, key order kept), and
/// starts the request trace fetch. Replaces whatever drawer was open.
pub fn open_session(state: &Entity<AppState>, row: Arc<Map<String, Value>>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut view = DrawerView::new(state.clone(), window, cx);
        view.show_session(row, window, cx);
        view
    });
    show_sheet(view, window, cx);
}

/// Opens the drawer on one row of `status.prompts.recent`.
pub fn open_prompt(state: &Entity<AppState>, prompt: &PromptRewrite, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut view = DrawerView::new(state.clone(), window, cx);
        view.show_prompt(prompt, cx);
        view
    });
    show_sheet(view, window, cx);
}

fn show_sheet(view: Entity<DrawerView>, window: &mut Window, cx: &mut App) {
    window.open_sheet(cx, move |sheet, _, cx| {
        let p = theme::palette(cx);
        let title = view.read(cx).title();
        sheet
            .title(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .size(px(SHEET_WIDTH))
            // The page's drawer has no backdrop: the table behind stays usable.
            .overlay(false)
            .bg(p.surface)
            .child(view.clone())
    });
}

// ------------------------------------------------------------------------------------------
// View
// ------------------------------------------------------------------------------------------

/// What the drawer shows.
enum Content {
    Empty,
    Session {
        id: String,
        title: SharedString,
        rows: Vec<KvRow>,
        requests: Requests,
    },
    Prompt {
        title: SharedString,
        original: SharedString,
        sent: SharedString,
        at: SharedString,
    },
}

/// The "Requests" part of a session.
enum Requests {
    Loading,
    Empty,
    Failed(SharedString),
    /// Shown with `DrawerView::trace`.
    Table,
}

/// The drawer's content view (inside a `Sheet`).
pub struct DrawerView {
    state: Entity<AppState>,
    content: Content,
    trace: Option<Entity<TableState<TraceDelegate>>>,
    _fetch: Option<Task<()>>,
}

impl DrawerView {
    /// Entry point (see `ui/mod.rs`). Starts empty; use [`open_session`] / [`open_prompt`].
    pub fn new(state: Entity<AppState>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            state,
            content: Content::Empty,
            trace: None,
            _fetch: None,
        }
    }

    /// The sheet title.
    pub fn title(&self) -> SharedString {
        match &self.content {
            Content::Empty => "Session".into(),
            Content::Session { title, .. } | Content::Prompt { title, .. } => title.clone(),
        }
    }

    /// Shows a session and fetches its request trace.
    pub fn show_session(&mut self, row: Arc<Map<String, Value>>, window: &mut Window, cx: &mut Context<Self>) {
        let id = match row.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        let task = row.get("task").and_then(Value::as_str).unwrap_or_default();
        let rows = kv_rows(&row);
        info!("drawer: session with {} fields, fetching its request trace", rows.len());
        self.content = Content::Session {
            id: id.clone(),
            title: task_title(task).into(),
            rows,
            requests: Requests::Loading,
        };
        self.trace = None;
        let path = api::session_requests_path(&id);
        let fetch = self.state.read(cx).call(cx, move |client| client.get_value(&path));
        self._fetch = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = fetch.await;
            this.update_in(cx, |this, window, cx| this.apply_trace(&id, answer, window, cx))
                .ok();
        }));
        cx.notify();
    }

    /// Shows a rewritten prompt.
    pub fn show_prompt(&mut self, prompt: &PromptRewrite, cx: &mut Context<Self>) {
        self.content = Content::Prompt {
            title: format!("Prompt ({})", prompt.kind).into(),
            original: prompt.original.clone().into(),
            sent: prompt.sent.clone().into(),
            at: when(prompt.at).into(),
        };
        self.trace = None;
        self._fetch = None;
        cx.notify();
    }

    fn apply_trace(
        &mut self,
        for_id: &str,
        answer: Result<Value, ApiError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Content::Session { id, requests, .. } = &mut self.content else {
            return;
        };
        // A late answer for a session no longer shown is dropped.
        if id != for_id {
            return;
        }
        match answer {
            Ok(value) => match trace_table(&value) {
                Trace::Empty => {
                    info!("drawer: request trace has 0 rows");
                    *requests = Requests::Empty;
                }
                Trace::Table(table) => {
                    info!(
                        "drawer: request trace has {} rows, {} columns",
                        table.rows.len(),
                        table.headers.len()
                    );
                    *requests = Requests::Table;
                    let delegate = TraceDelegate::new(table);
                    self.trace = Some(cx.new(|cx| TableState::new(delegate, window, cx)));
                }
            },
            Err(error) => {
                debug!("drawer: request trace failed: {error:?}");
                *requests = Requests::Failed(api_message(&error).into());
            }
        }
        cx.notify();
    }

    fn session_body(&self, rows: &[KvRow], requests: &Requests, p: &Palette, cx: &App) -> AnyElement {
        let mono = theme::mono(cx);
        let kv = v_flex().w_full().children(rows.iter().map(|row| {
            let value = div()
                .flex_1()
                .min_w_0()
                .px(theme::SM)
                .py(theme::XS)
                .when(row.numeric, |d| d.text_right().font_features(theme::tabular()))
                .when(row.mono, |d| d.font_family(mono.clone()).text_size(theme::MONO))
                .child(row.value.clone())
                .children(
                    row.note
                        .clone()
                        .map(|note| div().text_size(theme::CAPTION).text_color(p.dim).child(note)),
                );
            div()
                .flex()
                .w_full()
                .border_b_1()
                .border_color(p.hairline)
                .child(
                    div()
                        .w(gpui::relative(0.42))
                        .flex_none()
                        .px(theme::SM)
                        .py(theme::XS)
                        .text_color(p.dim)
                        .child(row.label.clone()),
                )
                .child(value)
        }));
        let trace: AnyElement = match requests {
            Requests::Loading => div().child("Loading…").into_any_element(),
            Requests::Empty => div().child(NO_TRACE).into_any_element(),
            Requests::Failed(message) => div().child(message.clone()).into_any_element(),
            Requests::Table => match &self.trace {
                Some(table) => {
                    let rows = table.read(cx).delegate().rows.len();
                    let height = (TRACE_ROW * (rows as f32 + 1.) + 2.).min(TRACE_MAX_HEIGHT);
                    div()
                        .w_full()
                        .h(px(height))
                        .child(DataTable::new(table).with_size(Size::Small).bordered(true))
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
        };
        v_flex()
            .w_full()
            .gap(theme::MD)
            .pb(theme::LG)
            .child(kv)
            .child(
                v_flex()
                    .gap(theme::ICON_GAP)
                    .child(heading("Requests", p))
                    // The page's container is `.dim`: the whole trace reads dim.
                    .child(div().w_full().text_color(p.dim).child(trace)),
            )
            .into_any_element()
    }

    fn prompt_body(
        &self,
        original: &SharedString,
        sent: &SharedString,
        at: &SharedString,
        p: &Palette,
        cx: &App,
    ) -> AnyElement {
        let mono = theme::mono(cx);
        let pre = |text: &SharedString| {
            div()
                .w_full()
                .px(theme::MD)
                .py(theme::SM)
                .rounded(theme::RADIUS_ROW)
                .border_1()
                .border_color(p.hairline)
                .bg(p.ink_alpha(0.04))
                .font_family(mono.clone())
                .text_size(theme::MONO)
                .whitespace_normal()
                .child(text.clone())
        };
        v_flex()
            .w_full()
            .gap(theme::MD)
            .pb(theme::LG)
            .child(
                v_flex()
                    .gap(theme::ICON_GAP)
                    .child(heading("You typed", p))
                    .child(pre(original)),
            )
            .child(
                v_flex()
                    .gap(theme::ICON_GAP)
                    .child(heading("Sent to the model", p))
                    .child(pre(sent)),
            )
            .child(div().text_color(p.dim).child(at.clone()))
            .into_any_element()
    }
}

/// The page's `h3.dim` (12 px).
fn heading(text: &'static str, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

impl Render for DrawerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        match &self.content {
            Content::Empty => div().into_any_element(),
            Content::Session { rows, requests, .. } => self.session_body(rows, requests, &p, cx),
            Content::Prompt { original, sent, at, .. } => self.prompt_body(original, sent, at, &p, cx),
        }
    }
}

// ------------------------------------------------------------------------------------------
// Trace table
// ------------------------------------------------------------------------------------------

/// The request trace in a virtualised `DataTable`.
pub struct TraceDelegate {
    headers: Vec<SharedString>,
    widths: Vec<f32>,
    rows: Vec<Vec<(SharedString, bool)>>,
}

impl TraceDelegate {
    fn new(table: TraceTable) -> Self {
        let widths = table
            .headers
            .iter()
            .enumerate()
            .map(|(col, header)| {
                let widest = table
                    .rows
                    .iter()
                    .map(|row| row.get(col).map_or(0, |cell| cell.text.chars().count()))
                    .max()
                    .unwrap_or(0)
                    .max(header.chars().count());
                (widest as f32 * 7.2 + 22.).clamp(56., 260.)
            })
            .collect();
        Self {
            headers: table.headers.into_iter().map(SharedString::from).collect(),
            widths,
            rows: table
                .rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|c| (SharedString::from(c.text), c.numeric))
                        .collect()
                })
                .collect(),
        }
    }
}

impl TableDelegate for TraceDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.headers.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let name = self.headers.get(col_ix).cloned().unwrap_or_default();
        Column::new(SharedString::from(format!("c{col_ix}")), name).width(px(self
            .widths
            .get(col_ix)
            .copied()
            .unwrap_or(80.)))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some((text, numeric)) = self.rows.get(row_ix).and_then(|r| r.get(col_ix)).cloned() else {
            return div().into_any_element();
        };
        // Header cells stay left-aligned like the page's `th`; number cells are right-aligned.
        div()
            .w_full()
            .when(numeric, |d| d.text_right().font_features(theme::tabular()))
            .child(text)
            .into_any_element()
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.rows
            .get(row_ix)
            .and_then(|r| r.get(col_ix))
            .map(|(text, _)| text.to_string())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => panic!("not an object"),
        }
    }

    #[test]
    fn labelled_keys_come_first_then_the_rest_in_json_order() {
        let x = row(json!({
            "id": "c1", "task": "fix [$skill](/a/SKILL.md) now", "model": "gpt-5.5", "repo": null,
            "mode": "proxy", "background": null, "ab_arm": "on", "requests": 3, "packs_added": 2,
            "started_at": 0, "finished_at": 0, "net_share": 0.25, "net_tokens": -1200,
            "lge_breaks": 0, "first_lge_break_item": null, "extra": {"a": [1, 2]}, "flag": true, "empty": ""
        }));
        let rows = kv_rows(&x);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Conversation",
                "Task",
                "Model",
                "Folder",
                "Mode",
                "Requests",
                "Net",
                "Net share",
                "Started",
                "Last request",
                "background",
                "ab arm",
                "packs added",
                "lge breaks",
                "first lge break item",
                "extra",
                "flag",
                "empty",
            ]
        );
        let value = |label: &str| rows.iter().find(|r| r.label == label).unwrap().clone();
        assert_eq!(value("Task").value, "fix $skill now");
        assert_eq!(value("Folder").value, UNKNOWN);
        assert_eq!(value("Requests").value, "3");
        assert!(value("Requests").numeric);
        assert_eq!(value("Net").value, "-1,200");
        assert_eq!(value("Net share").value, "25.0%");
        assert_eq!(value("Started").value, UNKNOWN, "0 is unknown for *_at keys");
        assert_eq!(value("first lge break item").value, UNKNOWN);
        assert_eq!(value("extra").value, r#"{"a":[1,2]}"#);
        assert!(value("extra").mono);
        assert_eq!(value("flag").value, "true");
        assert!(!value("flag").numeric);
        assert_eq!(value("empty").value, UNKNOWN);
        assert_eq!(value("ab arm").value, "on");
    }

    #[test]
    fn thinking_shows_its_share_and_what_openai_left_out() {
        let shown = |value: Value| -> Vec<KvRow> { kv_rows(&row(value)).into_iter().skip(1).collect() };
        let rows = shown(json!({
            "output_tokens": 21_000, "reasoning_tokens": 6_400,
            "withheld_reasoning": {"items": 3, "reasons": {"prefix_mismatch": 2, "turn_boundary": 1}}
        }));
        assert_eq!(
            (rows[0].label.as_str(), rows[0].value.as_str()),
            ("Thinking tokens", "6,400")
        );
        assert_eq!(rows[0].note.as_deref(), Some("30% of the output"));
        assert_eq!(
            (rows[1].label.as_str(), rows[1].value.as_str(), rows[1].mono),
            ("Earlier thinking left out by OpenAI", "3 times", false)
        );
        assert_eq!(
            rows[1].note.as_deref(),
            Some(
                "The conversation before it had changed (2). A new turn had begun, which is normal (1). The model \
                 has to think again about what is left out."
            )
        );

        let note = |value: Value| withheld_note(&from_value(&value));
        assert_eq!(
            note(json!({"items": 1, "reasons": {"prefix_mismatch": 1}})),
            "The conversation before it had changed. The model has to think again about what is left out."
        );
        assert_eq!(
            note(json!({"items": 4, "reasons": {"turn_boundary": 4}})),
            "A new turn had begun, which is normal."
        );
        assert_eq!(
            note(json!({"items": 1, "reasons": {"end_user_mismatch": 1}})),
            "OpenAI's reason: end user mismatch. The model has to think again about what is left out."
        );
        assert_eq!(
            note(json!({"items": 2})),
            "The model has to think again about what is left out."
        );

        // Nothing was written, and nothing was left out.
        let rows = shown(json!({"output_tokens": 0, "reasoning_tokens": 0, "withheld_reasoning": null}));
        assert_eq!((rows[0].value.as_str(), &rows[0].note), ("0", &None));
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn dates_and_titles_follow_the_page() {
        assert_eq!(task_title(""), NO_TYPED_MESSAGE);
        assert_eq!(task_title("[@a.rs](src/a.rs)"), "@a.rs");
        let formatted = kv_value("finished_at", &json!(1_797_487_164));
        assert!(formatted.ends_with(" AM") || formatted.ends_with(" PM"), "{formatted}");
        assert_eq!(kv_value("finished_at", &json!("nope")), "Invalid Date");
    }

    #[test]
    fn trace_columns_skip_objects_arrays_and_nulls_of_the_first_request() {
        let answer = json!({"thread": "c1", "known": true, "requests": [
            {"request": 1, "status": 200, "retried": false, "usage_found": true, "input_tokens": 12345,
             "proxy_added_tokens": null, "largest_outputs": [{"command": "x", "tokens": 1, "shortened": false}]},
            {"request": 2, "status": 200, "retried": true, "usage_found": false}
        ]});
        let Trace::Table(table) = trace_table(&answer) else {
            panic!("expected a table");
        };
        assert_eq!(
            table.headers,
            ["request", "status", "retried", "usage found", "input tokens"]
        );
        assert_eq!(table.rows.len(), 2);
        assert_eq!(
            table.rows[0][4],
            TraceCell {
                text: "12,345".into(),
                numeric: true
            }
        );
        assert_eq!(table.rows[1][2].text, "true");
        assert_eq!(table.rows[1][4].text, "", "a missing key prints as empty");
        assert_eq!(trace_table(&json!({"requests": []})), Trace::Empty);
        assert_eq!(trace_table(&json!({})), Trace::Empty);
    }

    #[test]
    fn api_errors_show_the_daemons_message() {
        let error = ApiError::Status {
            status: 400,
            message: "no agent home folder is configured".into(),
        };
        assert_eq!(api_message(&error), "no agent home folder is configured");
    }
}

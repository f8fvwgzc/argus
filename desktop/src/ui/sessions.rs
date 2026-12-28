//! Sessions page: what each session through the proxy sent, Codex's background requests, the
//! before/after table and Import past Codex sessions.
//!
//! The numbers of the web page's Sessions panel (`crates/argus-proxy/src/ui.html`, spec
//! `.notes/map_web-ui.md` §4.1 and §7), formatted by the same `n`/`nn`/`pct`/`rate` from
//! `widgets`. Rows keep the daemon's order (sessions newest first); no table is sortable.
//!
//! - On top the numbers of the listed sessions together ([`numbers`]), then the sessions over
//!   the whole width, then the background requests next to before and after, and at the end the
//!   counts that belong to no table, as text.
//! - The three tables have one shape ([`Lines`]): a name with a dim line under it, then numbers
//!   with what qualifies them under them (the cached share under the input). That keeps every
//!   table inside its card. The whole record of a session is in its drawer.
//! - Rows and texts are rebuilt only when the status snapshot changes (`Arc::ptr_eq`), so a
//!   poll that changed nothing costs no work here.
//! - A click on a session row (or the arrow keys once the table has focus) opens the drawer
//!   ([`drawer::open_session`]) with the row's raw JSON, so the drawer lists keys in the
//!   daemon's order.
//! - Import past Codex sessions: `POST import-history {}`; the outcome is a toast, then the
//!   status is polled again. The page asks no confirmation for it (it only adds records).
//! - The compaction what-if is fetched once, the first time its disclosure is opened, and again
//!   only after a failure (the page's `dataset.loaded` flag).

use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, Subscription, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::notification::Notification;
use gpui_component::table::{Column, TableDelegate, TableEvent, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::{Map, Value};

use crate::api;
use crate::api::models::{
    BackgroundRow, CompactWhatIf, Guardian, ImportedHistory, LongSessions, ModeTotals, Packs, SessionRow, Status,
    UnreadScripts, from_value,
};
use crate::log::{debug, info};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache::{empty_row, mixed_text, note, read_only_table};
use crate::ui::drawer::{self, api_message, task_title};
use crate::ui::icons;
use crate::ui::rules::{bold_ranges, content_width};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, Pair};
use crate::ui::widgets::{self, UNKNOWN, counted, js_round, n, nn, pct, rate, to_fixed, when};

/// Height of a row of the three tables: two lines.
const TWO_LINES: Pixels = px(46.);
/// What the page has over and under the sessions table: the header, the numbers, the card's head.
const AROUND_TABLE: f32 = 356.;
/// What each of the two columns of text under the cards needs.
const TEXT_LEAST: f32 = 482.;
/// Widest line of the texts at the end of the page: about 110 characters.
const TEXT_WIDTH: Pixels = px(620.);

// ------------------------------------------------------------------------------------------
// Texts
// ------------------------------------------------------------------------------------------

/// Title of the sessions card.
pub const SESSIONS_TITLE: &str = "Sessions through the proxy";
/// On the right of that title.
pub const SESSIONS_HINT: &str = "click a row for its details";
/// The sessions table without rows.
pub const NO_SESSIONS: &str = "No session has gone through the proxy yet.";
/// Starts the line about long sessions, in the warning colour.
const LONG_SESSIONS: &str = "Long sessions:";
/// The what-if disclosure's summary.
pub const WHATIF_SUMMARY: &str = "What if Codex compacted sooner? (an estimate, read from Codex's own session files)";
/// Title of the background card.
pub const BACKGROUND_TITLE: &str = "Codex's background requests";
/// Its note, verbatim.
pub const BACKGROUND_NOTE: &str = "Approval reviews, reviews, titles, recaps, memory, an app's own prompts: no pack, left out of the holdout \
     comparison and of before and after. Requests for a compaction's summary are counted under compaction and stay \
     in their session (each re-sends the history: its input is counted per request).";
/// The background table without rows.
pub const NO_BACKGROUND: &str = "No background request yet.";
/// Title of the before/after card.
pub const MODES_TITLE: &str = "Before and after";
/// Its note; the `true` part is monospace.
const MODES_NOTE: [(&str, bool); 3] = [
    (
        "Averages per session, over every stored session. Sessions of an ",
        false,
    ),
    ("argus ab", true),
    (
        " run are counted apart; runs recorded before Argus tagged them cannot be told apart and count as through \
         the proxy. Importing past sessions reads token counts from the agent's session files to get a baseline. No \
         conversation text is stored.",
        false,
    ),
];
/// The before/after table without rows.
pub const NO_MODES: &str = "Nothing measured yet.";
/// The import button.
pub const IMPORT_LABEL: &str = "Import past Codex sessions";

// ------------------------------------------------------------------------------------------
// Numbers and rows (pure functions, unit-tested)
// ------------------------------------------------------------------------------------------

/// A number over the tables: label, value, and the quiet line under it (may be empty).
type Number = (&'static str, SharedString, SharedString);

/// The numbers over the tables: the listed sessions together, without background sessions (they
/// have a card of their own). What is counted per request leaves out sessions recorded before
/// requests were counted.
pub fn numbers(s: &Status) -> [Number; 5] {
    let (mut listed, mut input, mut cached) = (0_i64, 0_i64, 0_i64);
    // Of the sessions whose requests were counted.
    let (mut known, mut requests) = (0_i64, 0_i64);
    let (mut known_input, mut known_output, mut known_reasoning) = (0_i64, 0_i64, 0_i64);
    for x in s.foreground_sessions() {
        listed += 1;
        input += x.input_tokens;
        cached += x.cached_input_tokens;
        if let Some(count) = x.requests.filter(|count| *count > 0) {
            known += 1;
            requests += count;
            known_input += x.input_tokens;
            known_output += x.output_tokens;
            known_reasoning += x.reasoning_tokens;
        }
    }
    let background = s.sessions.len() as i64 - listed;
    let stored: i64 = s
        .modes
        .iter()
        .filter(|m| matches!(m.mode.as_str(), "proxy" | "proxy-holdout" | "ab"))
        .map(|m| m.sessions)
        .sum();
    let each = |total: i64, of: i64| (of > 0).then(|| js_round(total as f64 / of as f64));
    let number = |label, value: String, note: Option<String>| (label, value.into(), note.unwrap_or_default().into());
    [
        number(
            "Sessions",
            n(listed),
            Some(if stored > listed {
                format!("the newest of {}", n(stored))
            } else if background > 0 {
                format!("{} more in background", n(background))
            } else {
                "through the proxy".into()
            }),
        ),
        number(
            "Requests",
            nn((known > 0).then_some(requests)),
            each(requests, known).map(|mean| {
                if known < listed {
                    format!("in {} of {} sessions", n(known), n(listed))
                } else {
                    format!("{} per session", n(mean))
                }
            }),
        ),
        number(
            "Input per request",
            nn(each(known_input, requests)),
            (requests > 0).then(|| "tokens on average".into()),
        ),
        number(
            "Cached input",
            pct(cached, input),
            (input > 0).then(|| format!("of {} tokens", n(input))),
        ),
        number(
            "Output per request",
            nn(each(known_output, requests)),
            share(known_reasoning, known_output, "thinking"),
        ),
    ]
}

/// The dim second line of a session: what it was, where, and what Argus added.
pub fn session_subline(x: &SessionRow) -> String {
    let filled = |text: &Option<String>| text.clone().filter(|t| !t.is_empty());
    let mut parts = Vec::new();
    if let Some(label) = filled(&x.background) {
        parts.push(format!("background: {label}"));
    }
    if !x.model.is_empty() {
        parts.push(x.model.clone());
    }
    if let Some(repo) = filled(&x.repo) {
        parts.push(repo.rsplit('/').next().unwrap_or(&repo).to_string());
    }
    if !x.recommended_level.is_empty() {
        let applied = if x.applied_level.is_empty() { "" } else { " (applied)" };
        parts.push(format!("router: {}{applied}", x.recommended_level));
    }
    if x.mode == "proxy-holdout" {
        parts.push("held out".into());
    }
    if let Some(arm) = filled(&x.ab_arm) {
        parts.push(format!("Argus ab arm {arm}"));
    }
    parts.join(" · ") + &widgets::packs_of(x)
}

/// A number cell: the number, what qualifies it under it, and a tooltip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NumCell {
    pub main: SharedString,
    pub dim: Option<SharedString>,
    pub tip: Option<SharedString>,
}

impl NumCell {
    fn new(main: impl Into<SharedString>) -> Self {
        Self {
            main: main.into(),
            ..Self::default()
        }
    }

    fn dim(mut self, dim: Option<String>) -> Self {
        self.dim = dim.map(SharedString::from);
        self
    }

    fn tip(mut self, tip: Option<String>) -> Self {
        self.tip = tip.map(SharedString::from);
        self
    }
}

/// "81% cached": a part of a number, when there is a number.
fn share(part: i64, whole: i64, word: &str) -> Option<String> {
    (whole > 0).then(|| format!("{} {word}", pct(part, whole)))
}

/// The number cells of a session, in column order: requests, input, output, kept out, net.
pub fn session_cells(x: &SessionRow) -> Vec<NumCell> {
    vec![
        NumCell::new(nn(x.requests)).dim(x.mean_input_tokens.map(|mean| format!("{} input each", n(mean)))),
        NumCell::new(n(x.input_tokens)).dim(share(x.cached_input_tokens, x.input_tokens, "cached")),
        NumCell::new(n(x.output_tokens))
            .dim(share(x.reasoning_tokens, x.output_tokens, "thinking"))
            .tip((x.reasoning_tokens != 0).then(|| counted(x.reasoning_tokens, "thinking token"))),
        NumCell::new(n(x.removed_tokens_sent))
            .dim((x.added_tokens_sent != 0).then(|| format!("{} added", n(x.added_tokens_sent)))),
        NumCell::new(n(x.net_tokens)).dim((x.net_tokens != 0).then(|| rate(Some(x.net_share)))),
    ]
}

/// The number cells of a background row, in column order: requests, input, cached, removed.
/// Records of older versions count only a part of it; the cells say of how much.
pub fn background_cells(b: &BackgroundRow) -> Vec<NumCell> {
    let counted_any = b.input_counted_requests != 0;
    let missing = b.requests - b.input_counted_requests;
    let part = counted_any && missing > 0;
    let mut about_input = Vec::new();
    if part {
        about_input.push(format!("{} not counted (before v0.0.5)", counted(missing, "request")));
    }
    if b.sessions.is_some() && b.input_tokens != b.request_input_tokens {
        about_input.push(format!("Input tokens of its sessions: {}", n(b.input_tokens)));
    }
    let cached = match b.cached_tokens {
        None => NumCell::new(UNKNOWN),
        Some(cached) => {
            let (basis, input) = (b.cached_basis_tokens, b.request_input_tokens);
            let mut of = pct(cached, basis);
            let mut about = format!("{} uncached", nn(b.uncached_tokens));
            if basis < input {
                of.push_str(&format!(" of {}", n(basis)));
                about.push_str(&format!("\nover {} of {} input tokens", n(basis), n(input)));
            }
            NumCell::new(n(cached)).dim(Some(of)).tip(Some(about))
        }
    };
    vec![
        NumCell::new(n(b.requests)),
        NumCell::new(nn(counted_any.then_some(b.request_input_tokens)))
            .dim(part.then(|| format!("of {}", counted(b.input_counted_requests, "request"))))
            .tip((!about_input.is_empty()).then(|| about_input.join("\n"))),
        cached,
        NumCell::new(n(b.removed_tokens)),
    ]
}

/// The name of a before/after row, and what it means.
pub fn mode_label(mode: &str) -> (&str, &'static str) {
    match mode {
        "history" => ("Past sessions", "before Argus"),
        "proxy" => ("Through the proxy", ""),
        "proxy-holdout" => ("Held out", "rules in shadow"),
        "ab" => ("argus ab runs", "both arms"),
        other => (other, ""),
    }
}

/// The number cells of a before/after row: the sessions, then means per session, rounded like
/// `Math.round(x / Math.max(1, sessions))`.
pub fn mode_cells(m: &ModeTotals) -> Vec<NumCell> {
    let mean = |total: i64| js_round(total as f64 / m.sessions.max(1) as f64);
    let reasoning = mean(m.reasoning_tokens);
    vec![
        NumCell::new(n(m.sessions)),
        NumCell::new(n(mean(m.input_tokens))).dim(share(m.cached_input_tokens, m.input_tokens, "cached")),
        NumCell::new(n(mean(m.output_tokens)))
            .dim(share(m.reasoning_tokens, m.output_tokens, "thinking"))
            .tip((m.reasoning_tokens != 0).then(|| format!("{} per session", counted(reasoning, "thinking token")))),
    ]
}

/// `#long_note`: the long sessions joined by `, `, then `. ` and the server's note, after
/// [`LONG_SESSIONS`]. The ranges are the task names. `None` hides the note (and the what-if).
pub fn long_note(ls: &LongSessions) -> Option<(String, Vec<Range<usize>>)> {
    if ls.sessions.is_empty() {
        return None;
    }
    let mut text = LONG_SESSIONS.to_string();
    let mut names = Vec::new();
    for (ix, l) in ls.sessions.iter().enumerate() {
        text.push_str(if ix > 0 { ", " } else { " " });
        let cleaned = widgets::task_name(&l.task);
        let name = if cleaned.is_empty() { &l.id } else { &cleaned };
        let start = text.len();
        text.push_str(name);
        if text.len() > start {
            names.push(start..text.len());
        }
        text.push_str(&format!(
            " ({} requests, {} input tokens each on average, last request {})",
            n(l.requests),
            n(l.mean_input_tokens),
            when(l.finished_at)
        ));
    }
    text.push_str(". ");
    text.push_str(ls.note.as_deref().unwrap_or_default());
    Some((text, names))
}

/// `#packs_line`, with what an older daemon counted against the limit of packs.
pub fn packs_line(pk: &Packs) -> String {
    let line = format!(
        "Packs (sessions not held out): {} added, {} not added as already known, {} not added: no room left in the \
         conversation budget, {} not added: larger than a follow-up pack may be (600 tokens), {} retired after the \
         history was rewritten (compaction, edit, rollback). {} tokens of packs, notes and (in newer \
         records) templates for your requests sent over all requests since {}, every version; {} of them in sessions whose records count no pack (recorded before v0.0.2: their packs are \
         not counted above), {} in Codex's background sessions. Sessions recorded by v0.0.2 count their packs as \
         added (from their ledger), never as already known, no room or too large. Held-out sessions would have \
         added {}. {} typed messages were first seen while their folder had no graph yet (no pack, for good; see \
         the last index time of each folder). {} typed messages with a strong starting point got no pack because \
         their conversation was at its limit of 6 packs.",
        n(pk.added),
        n(pk.known),
        n(pk.over_budget),
        n(pk.too_large),
        n(pk.retired),
        n(pk.tokens_sent),
        when(pk.since),
        n(pk.tokens_sent_uncounted),
        n(pk.tokens_sent_background),
        n(pk.holdout_would_add),
        n(pk.no_graph),
        n(pk.at_limit),
    );
    if pk.at_limit_live_would_add == 0 {
        return line;
    }
    format!(
        "{line} At least {} of them only because packs that a compaction had taken away still counted.",
        n(pk.at_limit_live_would_add)
    )
}

/// `#unread_line`. The page prints the command as "Argus usage discover" (a rename slip); the
/// command is `argus`, as in the Before and after foot.
pub fn unread_line(us: &UnreadScripts) -> String {
    if us.outputs != 0 || us.tool_output_tokens != 0 {
        let share = match us.share {
            None => UNKNOWN.to_string(),
            Some(share) => format!("{}% of tool output", to_fixed(share * 100.0, 1)),
        };
        format!(
            "Scripts Argus could not read: {} outputs, {} tokens ({share}; outputs of 400 tokens or more, counted \
             once each). These are scripts that loop over commands, compute the command or merge several prints: \
             their output is judged by its content only. A count, nothing was changed. Run `argus usage discover \
             --days 3` to see the same share in Codex's own rollouts.",
            n(us.outputs),
            n(us.tokens)
        )
    } else {
        "Scripts Argus could not read: none counted yet (outputs of 400 tokens or more, counted once each; a count, \
         nothing was changed)."
            .into()
    }
}

/// `#guardian_line`: two paragraphs, or `None` when `guardian.threads` is 0.
pub fn guardian_lines(gd: &Guardian) -> Option<(String, String)> {
    if gd.threads == 0 {
        return None;
    }
    let split = |keys: &[&str]| -> String {
        keys.iter().find_map(|key| gd.splits.get(*key)).map_or_else(
            || "0".to_string(),
            |b| format!("{} requests, {} tokens", n(b.requests), n(b.shareable_uncached)),
        )
    };
    let without_parent = if gd.threads_without_parent != 0 {
        format!(" ({} threads recorded without a parent)", n(gd.threads_without_parent))
    } else {
        String::new()
    };
    let per_parent = gd
        .requests_per_parent
        .map(|r| format!(" ({} per parent)", to_fixed(r, 1)))
        .unwrap_or_default();
    let first = format!(
        "Guardian: its sessions are reviewer threads (one for each fork or replaced trunk), not approvals, and its \
         requests include resampled denials and retries. {} threads for {} parent threads{without_parent}, {} \
         requests{per_parent}; {} threads had a single request ({} of the threads' input).",
        n(gd.threads),
        n(gd.parents),
        n(gd.requests),
        n(gd.single_request_threads),
        pct(gd.single_request_input_tokens, gd.thread_input_tokens),
    );
    let second = format!(
        "Common prefix with the previous request of the same parent (a measurement, nothing was changed; token \
         counts of prefixes are estimates by item, and cached tokens are the provider's): {} requests had a previous \
         sibling, {} of them shared 1,024 tokens or more. At most {} tokens (about {} weighted) were shared with the \
         previous request and yet not cached: an upper bound, since a transcript window that slid cannot be \
         recovered by any key. By cause: overlapped (the previous response still streaming) {}; gap over 300 s {}; \
         key the same {}, key different {}; Argus changed bytes {}; same thread {}, new thread {}.",
        n(gd.with_previous),
        n(gd.long_prefix),
        n(gd.shareable_uncached),
        n(gd.shareable_uncached_weighted),
        split(&["overlapped"]),
        split(&["gap_over_300s"]),
        split(&["key_same"]),
        split(&["key_different"]),
        // Renamed daemons send `proxy_changed_bytes`; v0.0.20 sends `lge_changed_bytes`.
        split(&["proxy_changed_bytes", "lge_changed_bytes"]),
        split(&["same_thread"]),
        split(&["new_thread"]),
    );
    Some((first, second))
}

/// The toast after a successful import (the page's `say(…, 'ok')`; raw integers, no grouping).
pub fn import_message(r: &ImportedHistory) -> String {
    format!(
        "Imported {} past sessions ({} skipped, {} of Codex's background threads left out, {} unreadable).",
        r.imported, r.skipped, r.background, r.unreadable
    )
}

/// One long session of the compaction what-if.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatIfBlock {
    /// The stored session's task, or `session <first 8 of the id>`.
    pub title: String,
    /// False adds ` (not matched to a stored session)` after the title.
    pub matched: bool,
    /// ` (N requests, limit L, source, confidence c)`.
    pub info: String,
    /// One line per candidate limit.
    pub lines: Vec<String>,
    /// `The model at the current limit is off by …`.
    pub error_line: String,
}

/// The what-if as the page's `whatif_html` renders it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhatIfText {
    /// No long session: one sentence.
    Empty(String),
    Blocks {
        blocks: Vec<WhatIfBlock>,
        footer: String,
    },
}

/// The page's `whatif_html(w)`; `sessions` are the stored sessions used to name the analyses.
pub fn whatif_text(w: &CompactWhatIf, sessions: &[SessionRow]) -> WhatIfText {
    if w.sessions.is_empty() {
        return WhatIfText::Empty(format!(
            "No long session in Codex's session files of the last {} days.",
            n(w.days)
        ));
    }
    let blocks = w
        .sessions
        .iter()
        .map(|a| {
            let known = sessions.iter().find(|x| x.id == a.session_id);
            let (title, matched) = match known {
                Some(known) => (widgets::task_name(&known.task), true),
                None => (
                    format!("session {}", a.session_id.chars().take(8).collect::<String>()),
                    false,
                ),
            };
            let lines = a
                .candidates
                .iter()
                .filter(|c| c.limit.is_some() && !c.flags.iter().any(|f| f == "session limit"))
                .map(|c| {
                    let limit = n(c.limit);
                    if c.thrash {
                        format!("At {limit}: Codex would compact every few requests; no saving is shown.")
                    } else {
                        match c.delta_pct {
                            None => format!("At {limit}: no estimate."),
                            Some(delta) => format!(
                                "At {limit}: about {}% {} weighted input cost, {} more compactions, Codex works from \
                                 a summary after each.",
                                to_fixed(delta.abs(), 0),
                                if delta <= 0.0 { "less" } else { "more" },
                                n(c.run.compactions - a.model_run.compactions)
                            ),
                        }
                    }
                })
                .collect();
            WhatIfBlock {
                title,
                matched,
                info: format!(
                    " ({} requests, limit {}, {}, confidence {})",
                    n(a.work_requests),
                    n(a.limit),
                    a.limit_source,
                    a.confidence
                ),
                lines,
                error_line: format!(
                    "The model at the current limit is off by {}% from your measured totals.",
                    to_fixed(a.error_pct.cost, 1)
                ),
            }
        })
        .collect();
    WhatIfText::Blocks {
        blocks,
        footer: w.caveats.join(" "),
    }
}

// ------------------------------------------------------------------------------------------
// Rows and texts (formatted once per snapshot)
// ------------------------------------------------------------------------------------------

/// One row of a table, formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    name: SharedString,
    /// Dim, under the name.
    under: Option<SharedString>,
    /// Both in full: they may be cut in the table.
    tip: SharedString,
    cells: Vec<NumCell>,
}

impl Line {
    fn new(name: String, under: String, cells: Vec<NumCell>) -> Self {
        let tip = if under.is_empty() {
            name.clone()
        } else {
            format!("{name}\n{under}")
        };
        Self {
            name: name.into(),
            under: (!under.is_empty()).then(|| under.into()),
            tip: tip.into(),
            cells,
        }
    }

    fn session(x: &SessionRow) -> Self {
        Self::new(task_title(&x.task), session_subline(x), session_cells(x))
    }

    fn background(b: &BackgroundRow) -> Self {
        let sessions = match b.sessions {
            Some(sessions) => counted(sessions, "session"),
            None => format!("{UNKNOWN} sessions"),
        };
        Self::new(b.label.clone(), sessions, background_cells(b))
    }

    fn mode(m: &ModeTotals) -> Self {
        let (name, meaning) = mode_label(&m.mode);
        Self::new(name.into(), meaning.into(), mode_cells(m))
    }
}

/// What a click on a session row opens.
struct Listed {
    id: String,
    /// The row as the daemon sent it, for the drawer (key order kept).
    raw: Arc<Map<String, Value>>,
}

/// The sessions of a raw status in the daemon's order (background sessions included): their
/// rows, and what each opens.
fn session_lines(json: &Value) -> (Vec<Line>, Vec<Listed>) {
    json.get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let raw = Arc::new(value.as_object()?.clone());
            let row: SessionRow = from_value(value);
            Some((Line::session(&row), Listed { id: row.id, raw }))
        })
        .unzip()
}

/// The texts at the end of the page.
#[derive(Default)]
struct Texts {
    long_note: Option<(SharedString, Vec<Range<usize>>)>,
    packs_line: SharedString,
    unread_line: SharedString,
    guardian: Option<(SharedString, SharedString)>,
}

impl Texts {
    fn new(s: &Status) -> Self {
        Self {
            long_note: long_note(&s.long_sessions).map(|(text, names)| (text.into(), names)),
            packs_line: packs_line(&s.packs).into(),
            unread_line: unread_line(&s.unread_scripts).into(),
            guardian: guardian_lines(&s.guardian).map(|(a, b)| (a.into(), b.into())),
        }
    }
}

/// The compaction what-if's state.
enum WhatIf {
    NotLoaded,
    Loading,
    Loaded(Arc<WhatIfText>),
    Failed(SharedString),
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// What tells the three tables apart.
pub trait Kind: 'static {
    /// Starts the ids of its cells.
    const ID: &'static str;
    /// The name, then the numbers in the order of the cells. Each is as wide as its header, its
    /// numbers and the lines under them need.
    const COLS: &'static [Col];
    /// In place of the rows.
    const EMPTY: &'static str;
    /// The names are Codex's own words for something.
    const MONO: bool = false;
}

/// The sessions, newest first. The task takes all the room that is left.
pub struct Sessions;

impl Kind for Sessions {
    const ID: &'static str = "session";
    const COLS: &'static [Col] = &[
        Col::text("task", "Task", 120., 1.),
        Col::number("requests", "Requests", 122.),
        Col::number("input", "Input", 100.),
        Col::number("output", "Output", 104.),
        Col::number("kept_out", "Kept out", 108.),
        Col::number("net", "Net", 96.),
    ];
    const EMPTY: &'static str = NO_SESSIONS;
}

/// A number column that takes its part of the width that is left: in a table of short names the
/// numbers would stand far from them otherwise.
const fn spaced(key: &'static str, name: &'static str, width: f32) -> Col {
    Col {
        grow: 1.,
        ..Col::number(key, name, width)
    }
}

/// Codex's background requests, one row per kind.
pub struct Background;

impl Kind for Background {
    const ID: &'static str = "background";
    const COLS: &'static [Col] = &[
        Col::text("label", "Kind", 132., 2.),
        spaced("requests", "Requests", 80.),
        spaced("input", "Input", 112.),
        spaced("cached", "Cached", 114.),
        spaced("removed", "Removed", 82.),
    ];
    const EMPTY: &'static str = NO_BACKGROUND;
    const MONO: bool = true;
}

/// Before and after Argus, one row per group of sessions.
pub struct Modes;

impl Kind for Modes {
    const ID: &'static str = "mode";
    const COLS: &'static [Col] = &[
        Col::text("mode", "Group", 128., 2.),
        spaced("sessions", "Sessions", 80.),
        spaced("input", "Input", 94.),
        spaced("output", "Output", 104.),
    ];
    const EMPTY: &'static str = NO_MODES;
}

/// A table of [`Line`]s.
pub struct Lines<K> {
    rows: Vec<Line>,
    fit: Fit,
    kind: PhantomData<K>,
}

impl<K> Default for Lines<K> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            fit: Fit::default(),
            kind: PhantomData,
        }
    }
}

impl<K: Kind> Fitted for Lines<K> {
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

impl<K: Kind> TableDelegate for Lines<K> {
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
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let (cell, tip) = if col_ix == 0 {
            let name = if K::MONO {
                widgets::mono(row.name.clone(), cx)
            } else {
                div().child(row.name.clone())
            };
            (two_lines(name, row.under.clone(), &p), Some(row.tip.clone()))
        } else {
            let Some(cell) = row.cells.get(col_ix - 1) else {
                return div().into_any_element();
            };
            let number = div().child(cell.main.clone());
            (two_lines(number, cell.dim.clone(), &p), cell.tip.clone())
        };
        match tip {
            Some(tip) => cell
                .id((K::ID, row_ix * K::COLS.len() + col_ix))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element(),
            None => cell.into_any_element(),
        }
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = self.rows.get(row_ix)?;
        if col_ix == 0 {
            return Some(row.name.clone());
        }
        let cell = row.cells.get(col_ix - 1)?;
        Some(match &cell.dim {
            Some(dim) => format!("{}, {dim}", cell.main).into(),
            None => cell.main.clone(),
        })
    }

    /// The columns take the whole width: room after the last one would make the table scroll
    /// sideways.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        empty_row(K::EMPTY.into(), &theme::palette(cx))
    }
}

/// A cell of one line and a dim one under it, aligned as its column is.
fn two_lines(first: Div, second: Option<SharedString>, p: &Palette) -> Div {
    v_flex()
        .w_full()
        .font_features(theme::tabular())
        .child(first.w_full().truncate())
        .children(second.map(|text| {
            div()
                .w_full()
                .truncate()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(text)
        }))
}

/// Puts new rows into a table, and redraws it only when they differ.
fn set_rows<K: Kind>(table: &Entity<TableState<Lines<K>>>, rows: Vec<Line>, cx: &mut App) {
    table.update(cx, |table, cx| {
        if table.delegate().rows != rows {
            table.delegate_mut().rows = rows;
            cx.notify();
        }
    });
}

// ------------------------------------------------------------------------------------------
// View
// ------------------------------------------------------------------------------------------

/// Sessions view.
pub struct SessionsView {
    state: Entity<AppState>,
    /// The snapshot the tables were built from.
    snapshot: Option<Arc<Status>>,
    numbers: [Number; 5],
    sessions: Entity<TableState<Lines<Sessions>>>,
    /// What the rows of `sessions` open, in the same order.
    listed: Vec<Listed>,
    background: Entity<TableState<Lines<Background>>>,
    modes: Entity<TableState<Lines<Modes>>>,
    texts: Texts,
    /// Id of the session last opened in the drawer (keeps its row highlighted across polls).
    opened: Option<String>,
    importing: bool,
    /// The counts under the tables are folded at first: they explain the numbers to who asks.
    counts_open: bool,
    whatif_open: bool,
    whatif: WhatIf,
    /// Row counts last logged.
    logged: Option<(usize, usize, usize, usize)>,
    _whatif_fetch: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SessionsView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sessions = cx.new(|cx| read_only_table(Lines::default(), window, cx).row_selectable(true));
        let background = cx.new(|cx| read_only_table(Lines::default(), window, cx));
        let modes = cx.new(|cx| read_only_table(Lines::default(), window, cx));
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.sync(cx)),
            cx.subscribe_in(
                &sessions,
                window,
                |this: &mut Self, _, event: &TableEvent, window, cx| {
                    if let TableEvent::SelectRow(row_ix) = event {
                        this.open_row(*row_ix, window, cx);
                    }
                },
            ),
        ];
        let mut view = Self {
            state,
            snapshot: None,
            numbers: numbers(&Status::default()),
            sessions,
            listed: Vec::new(),
            background,
            modes,
            texts: Texts::default(),
            opened: None,
            importing: false,
            counts_open: false,
            whatif_open: false,
            whatif: WhatIf::NotLoaded,
            logged: None,
            _whatif_fetch: None,
            _subscriptions: subscriptions,
        };
        view.sync(cx);
        view
    }

    /// Rebuilds the rows and texts when the status snapshot changed; otherwise does nothing.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (status, json) = {
            let state = self.state.read(cx);
            (state.status.clone(), state.status_json.clone())
        };
        let (Some(status), Some(json)) = (status, json) else {
            return;
        };
        if self.snapshot.as_ref().is_some_and(|seen| Arc::ptr_eq(seen, &status)) {
            return;
        }
        let (lines, listed) = session_lines(&json);
        let background: Vec<Line> = status.background.iter().map(Line::background).collect();
        let modes: Vec<Line> = status.modes.iter().map(Line::mode).collect();

        let counts = (
            lines.len(),
            background.len(),
            modes.len(),
            status.long_sessions.sessions.len(),
        );
        if self.logged != Some(counts) {
            info!(
                "sessions view: {} session rows ({} background), {} background labels, {} before/after rows, \
                 {} long sessions",
                counts.0,
                status.sessions.iter().filter(|s| s.background.is_some()).count(),
                counts.1,
                counts.2,
                counts.3
            );
            self.logged = Some(counts);
        } else {
            debug!("sessions view: snapshot changed, rows rebuilt");
        }

        set_rows(&self.sessions, lines, cx);
        // Keep the highlight on the opened session only while it stays on the same row.
        let opened = self.opened.as_ref();
        self.sessions.update(cx, |table, cx| {
            if let Some(row_ix) = table.selected_row()
                && listed.get(row_ix).map(|session| &session.id) != opened
            {
                table.clear_selection(cx);
            }
        });
        set_rows(&self.background, background, cx);
        set_rows(&self.modes, modes, cx);
        self.listed = listed;
        self.numbers = numbers(&status);
        self.texts = Texts::new(&status);
        self.snapshot = Some(status);
        cx.notify();
    }

    fn open_row(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.listed.get(row_ix) else {
            return;
        };
        self.opened = Some(session.id.clone());
        drawer::open_session(&self.state, session.raw.clone(), window, cx);
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.importing {
            return;
        }
        self.importing = true;
        info!("sessions view: POST import-history");
        let task = self.state.read(cx).call(cx, |client| {
            client.post_slow::<ImportedHistory>(api::IMPORT_HISTORY, &serde_json::json!({}))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.importing = false;
                match result {
                    Ok(answer) => {
                        info!(
                            "sessions view: import-history imported {}, skipped {}, background {}, unreadable {}",
                            answer.imported, answer.skipped, answer.background, answer.unreadable
                        );
                        window.push_notification(Notification::success(import_message(&answer)), cx);
                        this.state.update(cx, |state, cx| state.refresh(cx));
                    }
                    Err(error) => {
                        info!("sessions view: import-history failed: {error:?}");
                        window.push_notification(Notification::error(api_message(&error)), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn toggle_whatif(&mut self, cx: &mut Context<Self>) {
        self.whatif_open = !self.whatif_open;
        if self.whatif_open && matches!(self.whatif, WhatIf::NotLoaded | WhatIf::Failed(_)) {
            self.whatif = WhatIf::Loading;
            info!("sessions view: GET compact-whatif");
            let task = self
                .state
                .read(cx)
                .call(cx, |client| client.get_slow::<CompactWhatIf>(api::COMPACT_WHATIF));
            self._whatif_fetch = Some(cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    this.whatif = match result {
                        Ok(answer) => {
                            info!(
                                "sessions view: compact-whatif has {} long sessions",
                                answer.sessions.len()
                            );
                            let sessions = this.snapshot.as_ref().map_or(&[][..], |s| s.sessions.as_slice());
                            WhatIf::Loaded(Arc::new(whatif_text(&answer, sessions)))
                        }
                        Err(error) => {
                            info!("sessions view: compact-whatif failed: {error:?}");
                            WhatIf::Failed(format!("Could not compute: {}", api_message(&error)).into())
                        }
                    };
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ rendering

    fn sessions_card(&self, p: &Palette, cx: &App) -> AnyElement {
        let hint = div()
            .flex_none()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(SESSIONS_HINT)
            .into_any_element();
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header(SESSIONS_TITLE, Some(hint), p))
            .child(sheet::table_box("sessions-all", &self.sessions, TWO_LINES, cx))
            .into_any_element()
    }

    fn background_card(&self, p: &Palette, cx: &App) -> AnyElement {
        widgets::pane(p)
            .child(widgets::section_header(BACKGROUND_TITLE, None, p))
            .child(note(BACKGROUND_NOTE, p))
            .child(sheet::table_box("background-all", &self.background, TWO_LINES, cx))
            .into_any_element()
    }

    fn modes_card(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let import = Button::new("sessions-import")
            .label(IMPORT_LABEL)
            .small()
            .outline()
            .rounded(theme::RADIUS_BUTTON)
            .loading(self.importing)
            .disabled(self.importing)
            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx)));
        widgets::pane(p)
            .child(widgets::section_header(MODES_TITLE, Some(import.into_any_element()), p))
            .child(note(mixed_text(MODES_NOTE, &theme::mono(cx)), p))
            .child(sheet::table_box("modes-all", &self.modes, TWO_LINES, cx))
            .into_any_element()
    }

    /// What stands under the cards: the warning about long sessions when there is one, and the
    /// counts that belong to no table, folded.
    fn texts(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let column = || {
            v_flex()
                .w_full()
                .flex_none()
                .px(theme::LG)
                .gap(theme::MD)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
        };
        let line = |text: &SharedString| div().max_w(TEXT_WIDTH).child(text.clone());
        let long = self.texts.long_note.as_ref().map(|(text, names)| {
            widgets::pane(p).w_full().flex_none().py(theme::LG).child(
                column()
                    .child(div().max_w(TEXT_WIDTH).child(long_text(text.clone(), names, p)))
                    .child(self.whatif_box(p, cx)),
            )
        });
        let open = self.counts_open;
        let head = sheet::fold(
            "sessions-counts",
            open,
            "How these numbers are counted",
            "Graph packs, scripts Argus could not read, and Codex's approval reviews",
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.counts_open = !this.counts_open;
            cx.notify();
        }));
        let counts = widgets::pane(p).w_full().flex_none().child(head).when(open, |card| {
            let packs = column().child(line(&self.texts.packs_line));
            let rest = column()
                .child(line(&self.texts.unread_line))
                .children(self.texts.guardian.iter().flat_map(|(a, b)| [line(a), line(b)]));
            let columns = Pair::new(TEXT_LEAST, TEXT_LEAST, window, cx);
            card.child(columns.show(packs.into_any_element(), rest.into_any_element()))
                .pb(theme::LG)
        });
        v_flex()
            .w_full()
            .flex_none()
            .gap(theme::LG)
            .children(long)
            .child(counts)
            .into_any_element()
    }

    fn whatif_box(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let open = self.whatif_open;
        let accent = p.accent;
        let summary = h_flex()
            .id("sessions-whatif")
            .items_start()
            .gap(theme::XS)
            .text_color(p.ink)
            .cursor_pointer()
            .hover(move |s| s.text_color(accent))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_whatif(cx)))
            .child(
                icons::dense_kit(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .flex_none()
                .mt(theme::XS)
                .size(px(12.)),
            )
            .child(div().flex_1().min_w_0().child(WHATIF_SUMMARY));
        let body = open.then(|| {
            let body: AnyElement = match &self.whatif {
                WhatIf::NotLoaded => div().child("Open to load.").into_any_element(),
                WhatIf::Loading => div().child("Reading the session files …").into_any_element(),
                WhatIf::Failed(message) => div().child(message.clone()).into_any_element(),
                WhatIf::Loaded(text) => whatif_element(text),
            };
            div().pl(theme::LG).child(body)
        });
        v_flex()
            .max_w(TEXT_WIDTH)
            .gap(theme::XS)
            .child(summary)
            .children(body)
            .into_any_element()
    }
}

/// The line about long sessions: its first words in the warning colour, the tasks in ink.
fn long_text(text: SharedString, names: &[Range<usize>], p: &Palette) -> StyledText {
    let medium = |color| HighlightStyle {
        color: Some(color),
        font_weight: Some(FontWeight::MEDIUM),
        ..HighlightStyle::default()
    };
    let highlights: Vec<_> = std::iter::once((0..LONG_SESSIONS.len(), medium(p.warn)))
        .chain(names.iter().map(|name| (name.clone(), medium(p.ink))))
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

/// The loaded what-if (already dim from its container).
fn whatif_element(text: &WhatIfText) -> AnyElement {
    match text {
        WhatIfText::Empty(sentence) => div().child(sentence.clone()).into_any_element(),
        WhatIfText::Blocks { blocks, footer } => v_flex()
            .gap(theme::SM)
            .children(blocks.iter().map(|block| {
                // The page bolds the "not matched" note too: it sits inside the `<b>`.
                let mut line = block.title.clone();
                if !block.matched {
                    line.push_str(" (not matched to a stored session)");
                }
                let bold = 0..line.len();
                line.push_str(&block.info);
                v_flex()
                    .child(div().child(bold_ranges(line, vec![bold])))
                    .children(block.lines.iter().map(|l| div().child(l.clone())))
                    .child(div().child(block.error_line.clone()))
            }))
            .child(div().child(footer.clone()))
            .into_any_element(),
    }
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if self.snapshot.is_none() {
            return widgets::empty_state(
                IconName::LoaderCircle,
                "Waiting for the proxy",
                "Argus shows the sessions as soon as the proxy answers.",
                &p,
            );
        }
        let most = sheet::rows_that_fit(window, TWO_LINES, AROUND_TABLE);
        let page = content_width(window, cx);
        let pair = Pair::tables::<Lines<Background>, Lines<Modes>>(window, cx);
        sheet::fit(&self.sessions, page, most, cx);
        sheet::fit(&self.background, pair.first(), most, cx);
        sheet::fit(&self.modes, pair.second(), most, cx);
        let facts = self
            .numbers
            .iter()
            .map(|(label, value, note)| Fact::new(*label, value.clone()).note(note.clone()))
            .collect();
        let background = self.background_card(&p, cx);
        let modes = self.modes_card(&p, cx);
        sheet::sheet(
            "sessions-page",
            [
                sheet::facts(facts, &p),
                self.sessions_card(&p, cx),
                pair.show(background, modes),
                self.texts(&p, window, cx),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::{Candidate, ErrorPct, GuardianSplit, LongSession, Run, WhatIfAnalysis};

    /// The number cells as `main|dim` pairs.
    fn words(cells: &[NumCell]) -> Vec<String> {
        cells
            .iter()
            .map(|cell| match &cell.dim {
                Some(dim) => format!("{}|{dim}", cell.main),
                None => cell.main.to_string(),
            })
            .collect()
    }

    fn tip(cell: &NumCell) -> Option<&str> {
        cell.tip.as_ref().map(|tip| tip.as_ref())
    }

    #[test]
    fn the_numbers_are_those_of_the_listed_sessions() {
        let session = |requests: Option<i64>, input: i64, cached: i64, output: i64, reasoning: i64| SessionRow {
            requests,
            input_tokens: input,
            cached_input_tokens: cached,
            output_tokens: output,
            reasoning_tokens: reasoning,
            ..Default::default()
        };
        let mode = |mode: &str, sessions: i64| ModeTotals {
            mode: mode.into(),
            sessions,
            ..Default::default()
        };
        let words = |s: &Status| numbers(s).map(|(label, value, note)| format!("{label}: {value} ({note})"));
        let mut s = Status {
            sessions: vec![
                session(Some(10), 100_000, 90_000, 1_000, 250),
                session(Some(20), 500_000, 400_000, 2_000, 500),
                SessionRow {
                    background: Some("title".into()),
                    ..session(Some(99), 9_000_000, 0, 9_000, 0)
                },
            ],
            modes: vec![mode("proxy", 2), mode("history", 70)],
            ..Default::default()
        };
        assert_eq!(
            words(&s),
            [
                "Sessions: 2 (1 more in background)",
                "Requests: 30 (15 per session)",
                "Input per request: 20,000 (tokens on average)",
                "Cached input: 82% (of 600,000 tokens)",
                "Output per request: 100 (25% thinking)",
            ],
            "without the background session, and without those before Argus"
        );
        // A record from before requests were counted: its tokens are known, its requests are not.
        s.sessions.push(session(None, 400_000, 0, 50_000, 0));
        s.modes.push(mode("proxy-holdout", 1_310));
        assert_eq!(
            words(&s),
            [
                "Sessions: 3 (the newest of 1,312)",
                "Requests: 30 (in 2 of 3 sessions)",
                "Input per request: 20,000 (tokens on average)",
                "Cached input: 49% (of 1,000,000 tokens)",
                "Output per request: 100 (25% thinking)",
            ]
        );
        assert_eq!(
            words(&Status::default()),
            [
                "Sessions: 0 (through the proxy)",
                "Requests: \u{2013} ()",
                "Input per request: \u{2013} ()",
                "Cached input: \u{2013} ()",
                "Output per request: \u{2013} ()",
            ]
        );
    }

    #[test]
    fn subline_and_cells_follow_the_page() {
        let x = SessionRow {
            model: "gpt-5.5".into(),
            repo: Some("/Users/me/code/repo-a".into()),
            recommended_level: "low".into(),
            applied_level: "low".into(),
            mode: "proxy-holdout".into(),
            ab_arm: Some("on".into()),
            packs_added: 2,
            requests: Some(12),
            mean_input_tokens: Some(180_724),
            input_tokens: 2_168_692,
            cached_input_tokens: 1_755_648,
            output_tokens: 4_000,
            reasoning_tokens: 1_000,
            removed_tokens_sent: 1_500,
            added_tokens_sent: 2_000,
            net_share: -0.1234,
            net_tokens: -500,
            ..Default::default()
        };
        assert_eq!(
            session_subline(&x),
            "gpt-5.5 · repo-a · router: low (applied) · held out · Argus ab arm on · packs: 2 added"
        );
        let cells = session_cells(&x);
        assert_eq!(
            words(&cells),
            [
                "12|180,724 input each",
                "2,168,692|81% cached",
                "4,000|25% thinking",
                "1,500|2,000 added",
                "-500|-12.3%",
            ]
        );
        assert_eq!(tip(&cells[2]), Some("1,000 thinking tokens"));

        assert_eq!(session_subline(&SessionRow::default()), "");
        assert_eq!(
            words(&session_cells(&SessionRow::default())),
            [UNKNOWN, "0", "0", "0", "0"],
            "nothing to say about a 0"
        );
        let background = SessionRow {
            background: Some("title".into()),
            model: "gpt-5.5".into(),
            ..Default::default()
        };
        assert_eq!(session_subline(&background), "background: title · gpt-5.5");
    }

    #[test]
    fn background_cells_say_how_much_was_counted() {
        let b = BackgroundRow {
            label: "review".into(),
            sessions: None,
            requests: 10,
            input_tokens: 99,
            request_input_tokens: 50_000,
            input_counted_requests: 7,
            cached_tokens: Some(30_000),
            uncached_tokens: Some(10_000),
            cached_basis_tokens: 40_000,
            removed_tokens: 1_234,
        };
        let cells = background_cells(&b);
        assert_eq!(
            words(&cells),
            ["10", "50,000|of 7 requests", "30,000|75% of 40,000", "1,234"]
        );
        assert_eq!(
            tip(&cells[1]),
            Some("3 requests not counted (before v0.0.5)"),
            "no session count: no session input either"
        );
        assert_eq!(
            tip(&cells[2]),
            Some("10,000 uncached\nover 40,000 of 50,000 input tokens")
        );
        assert_eq!(Line::background(&b).under.as_deref(), Some("\u{2013} sessions"));

        let whole = BackgroundRow {
            sessions: Some(1),
            requests: 8,
            input_tokens: 40_000,
            request_input_tokens: 40_000,
            input_counted_requests: 8,
            cached_tokens: Some(30_000),
            uncached_tokens: Some(10_000),
            cached_basis_tokens: 40_000,
            ..Default::default()
        };
        let cells = background_cells(&whole);
        assert_eq!(words(&cells), ["8", "40,000", "30,000|75%", "0"]);
        assert_eq!((tip(&cells[1]), tip(&cells[2])), (None, Some("10,000 uncached")));
        assert_eq!(Line::background(&whole).under.as_deref(), Some("1 session"));

        let bare = BackgroundRow {
            sessions: Some(2),
            input_tokens: 5,
            ..Default::default()
        };
        let cells = background_cells(&bare);
        assert_eq!(words(&cells), ["0", UNKNOWN, UNKNOWN, "0"]);
        assert_eq!(tip(&cells[1]), Some("Input tokens of its sessions: 5"));
    }

    #[test]
    fn modes_divide_by_at_least_one_session_and_round_like_math_round() {
        let m = ModeTotals {
            mode: "proxy".into(),
            sessions: 4,
            input_tokens: 10,
            cached_input_tokens: 5,
            output_tokens: 6,
            reasoning_tokens: 4,
        };
        let cells = mode_cells(&m);
        assert_eq!(words(&cells), ["4", "3|50% cached", "2|67% thinking"]);
        assert_eq!(tip(&cells[2]), Some("1 thinking token per session"));
        let none = ModeTotals {
            mode: "history".into(),
            output_tokens: 3,
            ..Default::default()
        };
        assert_eq!(words(&mode_cells(&none)), ["0", "0", "3|0% thinking"]);
        assert_eq!(mode_label("history"), ("Past sessions", "before Argus"));
        assert_eq!(mode_label("ab"), ("argus ab runs", "both arms"));
        assert_eq!(mode_label("other"), ("other", ""));
        assert_eq!(Line::mode(&m).under, None);
        assert_eq!(Line::mode(&none).tip, "Past sessions\nbefore Argus");
    }

    /// The widths of a table in a card: two borders and 8 px on both sides are not the table's.
    fn widths<K: Kind>(card: f32) -> (Vec<f32>, f32) {
        let table = card - 18.;
        (sheet::spread(K::COLS, table), table)
    }

    #[test]
    fn the_columns_fit_their_cards_and_their_names() {
        for (widths, table) in [
            widths::<Sessions>(theme::PAGE_MIN),
            widths::<Sessions>(700.),
            widths::<Background>(700.),
            widths::<Modes>(700.),
        ] {
            let all: f32 = widths.iter().sum();
            assert!(all <= table, "{all} px of columns in {table} px");
        }
        for col in [Sessions::COLS, Background::COLS, Modes::COLS].concat() {
            let name = col.name.len() as f32 * 7.5 + 20.;
            assert!(col.width >= name, "{} needs {name} px", col.name);
        }
    }

    #[test]
    fn a_wide_page_gives_its_width_to_the_tasks() {
        let (sessions, table) = widths::<Sessions>(1600.);
        assert!(sessions[0] > 1000., "{}", sessions[0]);
        assert_eq!(sessions.iter().sum::<f32>(), table);
        // The short names of the other tables leave some for their numbers.
        for (widths, table) in [widths::<Background>(880.), widths::<Modes>(700.)] {
            assert!(widths.iter().sum::<f32>() > table - widths.len() as f32);
            assert!(widths[0] < table / 2., "{}", widths[0]);
        }
    }

    #[test]
    fn long_note_marks_the_names_and_ends_with_the_note() {
        let ls = LongSessions {
            sessions: vec![
                LongSession {
                    id: "abc".into(),
                    task: String::new(),
                    requests: 1200,
                    mean_input_tokens: 150_001,
                    ..Default::default()
                },
                LongSession {
                    id: "def".into(),
                    task: "fix [$x](y)".into(),
                    requests: 60,
                    mean_input_tokens: 9,
                    ..Default::default()
                },
            ],
            note: None,
            ..Default::default()
        };
        let (text, names) = long_note(&ls).unwrap();
        assert_eq!(
            text,
            "Long sessions: abc (1,200 requests, 150,001 input tokens each on average, last request \u{2013}), fix $x \
             (60 requests, 9 input tokens each on average, last request \u{2013}). "
        );
        assert_eq!(&text[names[0].clone()], "abc");
        assert_eq!(&text[names[1].clone()], "fix $x");
        assert_eq!(long_note(&LongSessions::default()), None);
    }

    #[test]
    fn foot_lines_are_verbatim() {
        let line = packs_line(&Packs {
            added: 1234,
            since: None,
            ..Default::default()
        });
        assert!(line.starts_with("Packs (sessions not held out): 1,234 added, 0 not added as already known,"));
        assert!(line.contains("sent over all requests since \u{2013}, every version;"));
        assert!(line.ends_with("their conversation was at its limit of 6 packs."));
        assert!(!line.contains("  "), "no doubled spaces from the line continuations");
        // An older daemon counted the packs that a compaction took away.
        let older = packs_line(&Packs {
            at_limit: 1254,
            at_limit_live_would_add: 1010,
            ..Default::default()
        });
        assert!(older.ends_with(
            "1,254 typed messages with a strong starting point got no pack because their conversation was at its \
             limit of 6 packs. At least 1,010 of them only because packs that a compaction had taken away still \
             counted."
        ));

        assert_eq!(
            unread_line(&UnreadScripts::default()),
            "Scripts Argus could not read: none counted yet (outputs of 400 tokens or more, counted once each; a \
             count, nothing was changed)."
        );
        let some = unread_line(&UnreadScripts {
            outputs: 3,
            tokens: 4500,
            tool_output_tokens: 7277,
            share: Some(0.0425),
        });
        assert!(some.starts_with(
            "Scripts Argus could not read: 3 outputs, 4,500 tokens (4.3% of tool output; outputs of 400 tokens"
        ));
        assert!(some.contains("Run `argus usage discover --days 3` to see"));
        let unknown = unread_line(&UnreadScripts {
            tool_output_tokens: 1,
            ..Default::default()
        });
        assert!(unknown.contains("0 tokens (\u{2013}; outputs"));
    }

    #[test]
    fn guardian_lines_need_threads_and_read_both_split_names() {
        assert_eq!(guardian_lines(&Guardian::default()), None);
        let mut gd = Guardian {
            threads: 5,
            parents: 2,
            requests: 9,
            requests_per_parent: Some(4.5),
            single_request_threads: 1,
            single_request_input_tokens: 1,
            thread_input_tokens: 4,
            ..Default::default()
        };
        gd.splits.insert(
            "lge_changed_bytes".into(),
            GuardianSplit {
                requests: 2,
                shareable_uncached: 3000,
            },
        );
        let (first, second) = guardian_lines(&gd).unwrap();
        assert!(first.ends_with(
            "5 threads for 2 parent threads, 9 requests (4.5 per parent); 1 threads had a single request (25% of the \
             threads' input)."
        ));
        assert!(second.contains("key the same 0, key different 0; Argus changed bytes 2 requests, 3,000 tokens;"));
        assert!(!second.contains("  "));
    }

    #[test]
    fn import_message_prints_raw_integers() {
        let r = ImportedHistory {
            imported: 1234,
            skipped: 2,
            unreadable: 0,
            background: 7,
        };
        assert_eq!(
            import_message(&r),
            "Imported 1234 past sessions (2 skipped, 7 of Codex's background threads left out, 0 unreadable)."
        );
    }

    #[test]
    fn whatif_names_sessions_and_filters_candidates() {
        let empty = CompactWhatIf {
            days: 30,
            ..Default::default()
        };
        assert_eq!(
            whatif_text(&empty, &[]),
            WhatIfText::Empty("No long session in Codex's session files of the last 30 days.".into())
        );
        let candidate =
            |limit: Option<i64>, delta: Option<f64>, thrash: bool, flags: &[&str], compactions: i64| Candidate {
                limit,
                delta_pct: delta,
                thrash,
                flags: flags.iter().map(|f| f.to_string()).collect(),
                run: Run {
                    compactions,
                    ..Default::default()
                },
                ..Default::default()
            };
        let w = CompactWhatIf {
            days: 30,
            caveats: vec!["An estimate.".into(), "Read only.".into()],
            sessions: vec![WhatIfAnalysis {
                session_id: "0123456789abcdef".into(),
                work_requests: 1500,
                limit: 272_000,
                limit_source: "config".into(),
                confidence: "ok".into(),
                model_run: Run {
                    compactions: 2,
                    ..Default::default()
                },
                error_pct: ErrorPct {
                    cost: -3.25,
                    ..Default::default()
                },
                candidates: vec![
                    candidate(Some(100_000), Some(-12.6), false, &[], 7),
                    candidate(Some(150_000), Some(4.4), false, &[], 3),
                    candidate(Some(200_000), None, false, &[], 2),
                    candidate(Some(80_000), Some(-50.), true, &["thrash"], 40),
                    candidate(Some(272_000), Some(0.), false, &["session limit"], 2),
                    candidate(None, Some(1.), false, &[], 0),
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let WhatIfText::Blocks { blocks, footer } = whatif_text(&w, &[]) else {
            panic!("expected blocks");
        };
        assert_eq!(blocks[0].title, "session 01234567");
        assert!(!blocks[0].matched);
        assert_eq!(
            blocks[0].info,
            " (1,500 requests, limit 272,000, config, confidence ok)"
        );
        assert_eq!(
            blocks[0].lines,
            [
                "At 100,000: about 13% less weighted input cost, 5 more compactions, Codex works from a summary after \
                 each.",
                "At 150,000: about 4% more weighted input cost, 1 more compactions, Codex works from a summary after \
                 each.",
                "At 200,000: no estimate.",
                "At 80,000: Codex would compact every few requests; no saving is shown.",
            ]
        );
        assert_eq!(
            blocks[0].error_line,
            "The model at the current limit is off by -3.3% from your measured totals."
        );
        assert_eq!(footer, "An estimate. Read only.");
        let stored = SessionRow {
            id: "0123456789abcdef".into(),
            task: "port [@ui](x)".into(),
            ..Default::default()
        };
        let WhatIfText::Blocks { blocks, .. } = whatif_text(&w, &[stored]) else {
            panic!("expected blocks");
        };
        assert_eq!(blocks[0].title, "port @ui");
        assert!(blocks[0].matched);
    }

    #[test]
    fn session_lines_keep_the_raw_rows_in_order() {
        let json = serde_json::json!({"sessions": [
            {"id": "b", "task": "", "requests": null, "zeta": 1, "alpha": 2},
            "not an object",
            {"id": "a", "task": "x", "background": "title"}
        ]});
        let (lines, listed) = session_lines(&json);
        assert_eq!((lines.len(), listed.len()), (2, 2));
        assert_eq!(listed[0].id, "b");
        assert_eq!(lines[0].name, drawer::NO_TYPED_MESSAGE);
        assert_eq!(lines[0].cells[0].main, UNKNOWN);
        let keys: Vec<&str> = listed[0].raw.keys().map(String::as_str).collect();
        assert_eq!(keys, ["id", "task", "requests", "zeta", "alpha"]);
        assert_eq!(lines[1].under.as_deref(), Some("background: title"));
        assert_eq!(lines[1].tip, "x\nbackground: title");
    }
}

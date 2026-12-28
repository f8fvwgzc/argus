//! Savings page: what broke the prompt cache, what Argus saves against held-out conversations, the
//! tests of new ideas, how much is thinking, and the compaction what-if.
//!
//! The numbers and the help texts are those of the web page's Savings tab
//! (`.notes/map_web-ui.md` §4.3, `#p_savings` in `crates/argus-proxy/src/ui.html`), laid out by
//! [`sheet`]:
//!
//! - **The numbers** on top are the page's five prompt-cache cards.
//! - **Does Argus save?**: the daemon's verdict in its own words (`status.proof.argus`), five
//!   metrics per conversation with and without Argus, the change in percent with its 95% interval,
//!   and the share held out (`POST settings {"holdout_share": Number(value) || 0}` on Save or
//!   Enter; the field follows the daemon's value unless it has the focus). A daemon without
//!   `proof` has the seven medians of both arms and their notes instead. While no number is
//!   known, the card has only the words.
//! - **Tests**: the map after a compaction, reading several things in one step, the focus line, and the
//!   notes about where the time goes and about tables and code that exist already, each with its modes
//!   (`POST settings {"working_map": …}` and the like) and what the daemon says of it. A setting the
//!   daemon does not send has no row, and without any of them there is no such card.
//! - **Thinking**: how much of the output and of the cost it is (`status.proof.thinking`), where the
//!   daemon counts it.
//! - **Prompt cache breaks**: the help note and what changed at each break. Next to it, or where
//!   there is room, the first requests of sessions that started with a history.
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
    AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _, FontWeight, HighlightStyle,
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
    CompactWhatIf, CopyTotals, CostWeights, Difference, Effect, Holdout, Monitor, NoteCounts, Prefix, Proof, Proofs,
    SessionRow, Settings, SettingsPatch, Status, Thinking,
};
use crate::log::info;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::cache::{self, num_cell, text_cell};
use crate::ui::parts;
use crate::ui::rules::{PendingMode, ROW, TWO_LINES, content_width, error_text, mode_buttons, number_over};
use crate::ui::sheet::{self, Col, Fact, Fit, Fitted, Pair, middle};
use crate::ui::widgets::{self, UNKNOWN, counted, js_round, js_string, n, pct, task_name, to_fixed};

/// What [`Proof`] compares, in the order of the table: (metric id, label).
pub const PROOF_METRICS: [(&str, &str); 5] = [
    ("cost_per_message", "Cost per message"),
    ("cost_per_request", "Cost per request"),
    (REQUESTS_PER_MESSAGE, "Requests per message"),
    ("output_tokens_per_request", "Tool output per request"),
    (THINKING_PER_MESSAGE, "Thinking per message"),
];
/// The one metric of a few units: its values have a decimal.
const REQUESTS_PER_MESSAGE: &str = "requests_per_message";
/// The one metric that an older daemon does not count: then it has no row.
const THINKING_PER_MESSAGE: &str = "reasoning_per_message";

/// The medians of a daemon without `proof`, in the page's order: (metric id, label).
pub const METRICS: [(&str, &str); 7] = [
    ("input_tokens", "Input"),
    ("cached_input_tokens", "Cached input"),
    ("uncached_input_tokens", "Uncached input"),
    ("output_tokens", "Output"),
    ("reasoning_tokens", "Thinking"),
    ("requests", "Requests"),
    ("removed_tokens_sent", "Kept out by Argus"),
];

/// Note of the "Does Argus save?" card: what the share over it is.
pub const HOLDOUT_NOTE: &str = "Share held out: this part of the new conversations goes out without Argus's shortened \
                                outputs, packs and notes. The templates for your requests are used in both groups, or in \
                                neither when \"Rewrite each request you type\" is off. \"Shorten what commands print\" \
                                works in both groups, so what it saves does not show here.";

/// Note of the "Tests" card.
pub const TESTS_NOTE: &str = "Ideas that may help, all unproven. Measure only counts and sends nothing. Test gives the \
                              idea to half of the cases, by a coin. All need \"Add graph context\" in Settings, the \
                              two lines also \"Rewrite each request you type\".";

/// Note of the "Prompt cache breaks" card.
pub const BREAKS_NOTE: &str = "A break caused by Argus is a bug: the bytes Argus sent for an earlier item changed. A \
                               client break is Codex changing its own history (a compaction, an edit). A cold restart \
                               is a response after more than 5 idle minutes that read less than half of the previous \
                               request from the cache.";

/// What the page has over and under the tables next to the holdout: the header, the numbers, the
/// words of a card.
const ABOVE_TABLES: f32 = 386.;
/// What the window shows besides the rows of the sessions, scrolled to them: the page's header,
/// the title of the card and its button.
const AROUND_SESSIONS: f32 = 276.;
/// A session of the what-if is at least this wide; as many stand in a row as fit.
const WHATIF_WIDTH: f32 = 420.;
/// What the holdout and the causes of cache breaks need next to each other.
const HALF: f32 = 520.;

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

/// What the "Does Argus save?" card shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HoldoutLines {
    /// The answer in one sentence; empty when the numbers have to speak for themselves.
    pub headline: SharedString,
    /// The numbers behind it, or when they appear; a paragraph each.
    pub detail: Vec<SharedString>,
    /// What a row is of: the name of the first column.
    pub per: &'static str,
    pub rows: Vec<HoldoutLine>,
    /// No value of any row is known: the card has no table.
    pub unknown: bool,
    /// The detail says what the share is, so the card's own note is not shown.
    pub explained: bool,
    /// What the rows are, for the note over them.
    pub reading: String,
    /// The foot under the table; empty when there is nothing to say.
    pub note: SharedString,
}

/// No value of any row is known.
fn nothing_known(rows: &[HoldoutLine]) -> bool {
    let unknown = |r: &HoldoutLine| [&r.with_argus, &r.held_out, &r.difference].map(|v| v.as_ref() == UNKNOWN);
    rows.iter().all(|r| unknown(r) == [true; 3])
}

/// Percent with a sign, `+3.2%`: a change, not a share.
fn signed(percent: f64) -> String {
    let text = to_fixed(percent, 1);
    match text.as_str() {
        "0.0" | "-0.0" => "0.0%".into(),
        _ if percent > 0. => format!("+{text}%"),
        _ => format!("{text}%"),
    }
}

/// The verdict on Argus and its table. The verdict's words are the daemon's: the app prints them
/// as they are, so that every place says the same.
pub fn proof_lines(proofs: &Proofs) -> HoldoutLines {
    let Proof {
        headline,
        detail,
        treated,
        control,
        effects,
        effects_other_weights,
        ..
    } = &proofs.argus;
    let typical = |arm: &BTreeMap<String, Option<f64>>, metric: &str| match arm.get(metric).copied().flatten() {
        Some(value) if metric == REQUESTS_PER_MESSAGE => to_fixed(value, 1),
        Some(value) => n(js_round(value)),
        None => UNKNOWN.into(),
    };
    let thinking = [treated, control]
        .iter()
        .any(|arm| arm.typical.contains_key(THINKING_PER_MESSAGE));
    let rows: Vec<HoldoutLine> = PROOF_METRICS
        .iter()
        .filter(|(metric, _)| thinking || *metric != THINKING_PER_MESSAGE)
        .map(|(metric, label)| {
            let effect = effects.iter().find(|effect| effect.metric == *metric);
            let interval = effect.and_then(|e| Some(format!("{} to {}", signed(e.low?), signed(e.high?))));
            HoldoutLine {
                metric: SharedString::from(*label),
                with_argus: typical(&treated.typical, metric).into(),
                held_out: typical(&control.typical, metric).into(),
                difference: effect
                    .and_then(|e| e.percent)
                    .map_or_else(|| UNKNOWN.into(), |percent| signed(percent).into()),
                interval: interval.unwrap_or_default().into(),
            }
        })
        .collect();
    // How many conversations these are is in the daemon's detail, right above.
    let mut reading =
        "Typical values (geometric means); copies and sub-agents count with their conversation. Cost per \
                       request and tool output per request count only conversations with at least 10 requests."
            .to_string();
    if thinking {
        reading.push_str(" Thinking is part of the cost already.");
    }
    if rows.iter().any(|r| !r.interval.is_empty()) {
        reading.push_str(
            " The difference compares conversations on the same model, so it is not exactly that of the two values; \
             the small line under it is its 95% interval.",
        );
    } else {
        reading.push_str(" Without a difference these values prove nothing: there are too few conversations.");
    }
    let unknown = nothing_known(&rows);
    let note = match unknown {
        true => [None, None],
        false => [cost_words(&proofs.weights), check_words(effects_other_weights)],
    };
    HoldoutLines {
        headline: if headline.is_empty() {
            NO_NUMBERS.into()
        } else {
            headline.clone().into()
        },
        detail: (!detail.is_empty())
            .then(|| detail.clone().into())
            .into_iter()
            .collect(),
        per: "Per conversation",
        rows,
        unknown,
        explained: proofs.argus.verdict == "off",
        reading,
        note: note.into_iter().flatten().collect::<Vec<_>>().join(" ").into(),
    }
}

/// What the table's cost is.
fn cost_words(weights: &CostWeights) -> Option<String> {
    (weights.uncached != 0.).then(|| {
        format!(
            "Cost counts an input token from the cache as {}, any other as {} and an output token as {}. It is not \
             money.",
            js_string(weights.cached),
            js_string(weights.uncached),
            js_string(weights.output)
        )
    })
}

/// The same two costs with other weights: a check that the answer does not hang on them.
fn check_words(effects: &[Effect]) -> Option<String> {
    let words: Vec<String> = [("cost_per_message", "message"), ("cost_per_request", "request")]
        .iter()
        .filter_map(|(metric, of)| {
            let percent = effects.iter().find(|effect| effect.metric == *metric)?.percent?;
            Some(format!("{} per {of}", signed(percent)))
        })
        .collect();
    (!words.is_empty()).then(|| format!("With other price weights: {}.", words.join(", ")))
}

/// The headline of a card whose numbers are still to come.
const NO_NUMBERS: &str = "No numbers yet";

/// Builds the table of a daemon without `proof` from the web page's numbers.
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
    let unknown = nothing_known(&rows);
    let mut reading = format!(
        "Medians of {} with Argus and {} held out.",
        counted(h.proxy.sessions, "session"),
        n(h.holdout.sessions)
    );
    if rows.iter().any(|r| !r.interval.is_empty()) {
        reading.push_str(" The small line under a difference is its 95% interval.");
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
    if !unknown {
        return HoldoutLines {
            per: "Per session",
            rows,
            reading,
            note: note.into(),
            ..Default::default()
        };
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
    if !note.is_empty() {
        waiting.push(note.into());
    }
    HoldoutLines {
        headline: NO_NUMBERS.into(),
        detail: waiting,
        per: "Per session",
        rows,
        unknown,
        reading,
        ..Default::default()
    }
}

/// An idea that may save more or give better answers, and is tested on the user's own work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Idea {
    WorkingMap,
    BatchReads,
    FocusLine,
    /// The notes: for right answers, no saving is claimed for them.
    Profiles,
    Tables,
    Duplicates,
}

impl Idea {
    pub const ALL: [Self; 6] = [
        Self::WorkingMap,
        Self::BatchReads,
        Self::FocusLine,
        Self::Profiles,
        Self::Tables,
        Self::Duplicates,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::WorkingMap => "Map after a compaction",
            Self::BatchReads => "Read several things in one step",
            Self::FocusLine => "Focus line",
            Self::Profiles => "Where the time goes",
            Self::Tables => "Tables that exist already",
            Self::Duplicates => "Code that exists already",
        }
    }

    /// What it does, in one line.
    pub fn what(self) -> &'static str {
        match self {
            Self::WorkingMap => {
                "After Codex shortens a conversation, Argus adds a small map: the files that were changed, what was \
                 made in them, and the files read most."
            }
            Self::BatchReads => "Argus asks Codex to read several things in one step, not one after the other.",
            Self::FocusLine => {
                "Argus asks Codex to go by what its tools have shown, and not to go over a settled question again."
            }
            Self::Profiles => {
                "With a message about speed, Argus adds the functions that held the time in a profile you imported \
                 under Flame graph."
            }
            Self::Tables => {
                "When Codex adds a table, Argus names the old tables closest to it, and all tables when Codex first \
                 reads a file of the database."
            }
            Self::Duplicates => "When Codex adds a function the project has already, Argus names both places.",
        }
    }

    /// The daemon's words for its modes. [`Idea::labels`] has the user's.
    pub fn modes(self) -> &'static [&'static str] {
        match self {
            Self::BatchReads | Self::FocusLine => &["off", "trial", "on"],
            _ => &["off", "shadow", "trial", "on"],
        }
    }

    pub fn labels(self) -> &'static [&'static str] {
        match self {
            Self::BatchReads | Self::FocusLine => &["Off", "Test", "On"],
            _ => &["Off", "Measure", "Test", "On"],
        }
    }

    /// Its mode in the settings; empty when the daemon does not have it.
    fn mode(self, settings: &Settings) -> &str {
        match self {
            Self::WorkingMap => &settings.working_map,
            Self::BatchReads => &settings.batch_reads,
            Self::FocusLine => &settings.focus_line,
            Self::Profiles => &settings.profile_notes,
            Self::Tables => &settings.table_notes,
            Self::Duplicates => &settings.duplicate_notes,
        }
    }

    /// What the daemon says of it: one short sentence, and the numbers behind it.
    fn words(self, status: &Status) -> Option<(&str, &str)> {
        let proof = status.proof.as_ref();
        fn note(counts: &NoteCounts) -> (&str, &str) {
            (&counts.headline, &counts.detail)
        }
        Some(match self {
            Self::WorkingMap => proof.map(|p| (p.working_map.headline.as_str(), p.working_map.detail.as_str()))?,
            Self::BatchReads => proof.map(|p| (p.batch_reads.headline.as_str(), p.batch_reads.detail.as_str()))?,
            Self::FocusLine => proof.map(|p| (p.focus_line.headline.as_str(), p.focus_line.detail.as_str()))?,
            Self::Profiles => note(&status.profile_notes),
            Self::Tables => note(&status.table_notes),
            Self::Duplicates => note(&status.duplicate_notes),
        })
    }

    /// `{"working_map": mode}` and the like.
    pub fn patch(self, mode: &str) -> SettingsPatch {
        let mode = Some(mode.to_string());
        match self {
            Self::WorkingMap => SettingsPatch {
                working_map: mode,
                ..Default::default()
            },
            Self::BatchReads => SettingsPatch {
                batch_reads: mode,
                ..Default::default()
            },
            Self::FocusLine => SettingsPatch {
                focus_line: mode,
                ..Default::default()
            },
            Self::Profiles => SettingsPatch {
                profile_notes: mode,
                ..Default::default()
            },
            Self::Tables => SettingsPatch {
                table_notes: mode,
                ..Default::default()
            },
            Self::Duplicates => SettingsPatch {
                duplicate_notes: mode,
                ..Default::default()
            },
        }
    }
}

/// One row of the "Tests" card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeaLine {
    pub idea: Idea,
    /// The mode it is in; none for a word this app does not know.
    pub mode: Option<&'static str>,
    /// The daemon's verdict, in its own words; empty from one that has none.
    pub headline: SharedString,
    pub detail: SharedString,
}

/// The ideas the daemon has, with how they stand.
pub fn idea_lines(status: &Status) -> Vec<IdeaLine> {
    Idea::ALL
        .into_iter()
        .filter(|idea| !idea.mode(&status.settings).is_empty())
        .map(|idea| {
            let mode = idea.mode(&status.settings);
            let (headline, detail) = idea.words(status).unwrap_or_default();
            IdeaLine {
                idea,
                mode: idea.modes().iter().copied().find(|known| *known == mode),
                headline: headline.to_string().into(),
                detail: detail.to_string().into(),
            }
        })
        .collect()
}

/// The numbers of the "Thinking" card, each with what it counts; none before the first is counted.
pub fn thinking_numbers(t: &Thinking) -> Vec<(String, String)> {
    if t.tokens == 0 && t.per_message.is_none() {
        return Vec::new();
    }
    let share = |share: Option<f64>| share.map_or_else(|| UNKNOWN.into(), |share| pct(share, 1));
    let per_message = t
        .per_message
        .map_or_else(|| UNKNOWN.into(), |tokens| n(js_round(tokens)));
    vec![
        (n(t.tokens), format!("tokens in {}", counted(t.window_days, "day"))),
        (share(t.share_of_output), "of the output".into()),
        // Worked out with the prices of tokens, not read from a bill.
        (share(t.share_of_cost), "of the cost, calculated".into()),
        (per_message, "per message you type".into()),
    ]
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
        row("no changed parent known", &m.copies.no_parent),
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
    WhatIfBody::Blocks {
        blocks,
        footer: w.caveats.join(" "),
    }
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// Delegate of the table of both arms.
#[derive(Default)]
pub struct HoldoutTable {
    /// The name of the first column.
    per: &'static str,
    rows: Vec<HoldoutLine>,
    fit: Fit,
}

impl Fitted for HoldoutTable {
    const COLS: &'static [Col] = &[
        // The longer of its two names.
        Col::text("metric", "Per conversation", 162., 1.),
        Col::number("with_argus", "With Argus", 96.),
        Col::number("held_out", "Held out", 96.),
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
        let mut column = sheet::column::<Self>(&self.fit, col_ix);
        if col_ix == 0 {
            column.name = self.per.into();
        }
        column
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
    ideas: Vec<IdeaLine>,
    /// Modes of the ideas that no snapshot shows yet.
    pending: BTreeMap<Idea, PendingMode>,
    cards: Vec<MonitorCard>,
    /// The share is being saved.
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
            ideas: Vec::new(),
            pending: BTreeMap::new(),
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
        self.pending.retain(|_, pending| pending.lasts(&status));
        self.shown = status.clone();
        let Some(status) = status else {
            cx.notify();
            return;
        };
        self.holdout = match &status.proof {
            Some(proofs) => proof_lines(proofs),
            None => holdout_lines(&status.holdout),
        };
        self.ideas = idea_lines(&status);
        self.cards = monitor_cards(&status.monitor);
        let rows = break_lines(&status.prefix);
        let (with_argus, held_out, differences) = match &status.proof {
            Some(Proofs { argus, .. }) => (argus.treated.families, argus.control.families, argus.effects.len()),
            None => {
                let h = &status.holdout;
                (h.proxy.sessions, h.holdout.sessions, h.differences.len())
            }
        };
        let counts = (
            with_argus,
            held_out,
            differences,
            rows.len(),
            status.prefix.conversations.len(),
        );
        if self.logged != Some(counts) {
            info!(
                "savings tab: verdict {:?}, {} rows ({} / {} held out, {} differences), {} tests, {} cache numbers, \
                 {} break rows of {} conversations, share {}",
                status.proof.as_ref().map(|proofs| proofs.argus.verdict.as_str()),
                self.holdout.rows.len(),
                counts.0,
                counts.1,
                counts.2,
                self.ideas.len(),
                self.cards.len(),
                counts.3,
                counts.4,
                js_string(status.settings.holdout_share)
            );
            self.logged = Some(counts);
        }
        let (arms, per) = (self.holdout.rows.clone(), self.holdout.per);
        self.arms.update(cx, |table, cx| {
            if table.delegate().per != per {
                table.delegate_mut().per = per;
                table.refresh(cx);
            }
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

    /// True while a write is in flight: two at once could lose one of them, as on the Rules page.
    fn busy(&self) -> bool {
        self.saving || self.pending.values().any(PendingMode::in_flight)
    }

    /// `POST settings {"working_map": mode}` and the like. The new mode shows at once;
    /// when the daemon did not take it, its own shows again.
    fn set_idea(&mut self, line: &IdeaLine, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let idea = line.idea;
        if self.busy() || self.shown_mode(line) == Some(mode) {
            return;
        }
        self.pending.insert(idea, PendingMode::new(mode));
        cx.notify();
        let patch = idea.patch(mode);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                let label = |mode: &str| {
                    let known = idea.modes().iter().position(|known| *known == mode);
                    known.map_or(UNKNOWN, |ix| idea.labels()[ix])
                };
                match result {
                    Ok(saved) if idea.mode(&saved) == mode => {
                        let seen = this.shown.clone();
                        if let Some(pending) = this.pending.get_mut(&idea) {
                            pending.done(seen);
                        }
                        window
                            .push_notification(Notification::success(format!("{}: {}.", idea.name(), label(mode))), cx);
                    }
                    Ok(saved) => {
                        this.pending.remove(&idea);
                        let text = format!("It stays on {}.", label(idea.mode(&saved)));
                        window.push_notification(Notification::error(text).title("The test was not changed"), cx);
                    }
                    Err(error) => {
                        this.pending.remove(&idea);
                        info!("changing a test failed: {error:?}");
                        window.push_notification(
                            Notification::error(error_text(&error)).title("The test was not changed"),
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

    /// The mode an idea shows: a change in progress wins over the snapshot.
    fn shown_mode(&self, line: &IdeaLine) -> Option<&'static str> {
        self.pending.get(&line.idea).map(|p| p.mode).or(line.mode)
    }

    /// `POST settings {"holdout_share": Number(value) || 0}`.
    fn save_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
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

    /// What Argus saves: the answer, the numbers behind it, and the share held out.
    fn holdout_pane(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (saving, busy) = (self.saving, self.busy());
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
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.save_share(window, cx))),
            )
            .into_any_element();
        let HoldoutLines {
            headline,
            detail,
            unknown,
            explained,
            reading,
            note,
            ..
        } = &self.holdout;
        let pane = widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Does Argus save?", Some(right), p))
            .when(!headline.is_empty(), |pane| {
                pane.child(verdict(headline, detail, p).px(theme::LG).pb(theme::MD))
            });
        if *unknown {
            return pane
                .when(!explained, |pane| pane.child(cache::note(HOLDOUT_NOTE, p)))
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

    /// The ideas that are tested, each with its modes and how it stands.
    fn ideas_pane(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.ideas.is_empty() {
            return None;
        }
        let busy = self.busy();
        let rows = self.ideas.iter().enumerate().map(|(ix, line)| {
            let (view, changed, modes) = (cx.weak_entity(), line.clone(), line.idea.modes());
            let shown = self.shown_mode(line);
            let buttons = mode_buttons(
                ("idea-mode", ix),
                line.idea.labels(),
                modes.iter().position(|mode| shown == Some(*mode)),
                busy,
                self.pending.get(&line.idea).is_some_and(PendingMode::in_flight),
                p,
                move |ix, window, cx| {
                    view.update(cx, |this, cx| this.set_idea(&changed, modes[ix], window, cx))
                        .ok();
                },
            );
            let words = std::slice::from_ref(&line.detail);
            v_flex()
                .w_full()
                .flex_none()
                .gap(theme::SM)
                .px(theme::LG)
                .py(theme::MD)
                .border_t_1()
                .border_color(p.hairline)
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .w_full()
                                .gap(theme::MD)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(theme::BODY)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(line.idea.name()),
                                )
                                .child(div().flex_none().child(buttons)),
                        )
                        .child(
                            div()
                                .text_size(theme::CAPTION)
                                .text_color(p.dim)
                                .child(line.idea.what()),
                        ),
                )
                .when(!line.headline.is_empty(), |row| {
                    row.child(verdict(&line.headline, words, p))
                })
        });
        let pane = widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Tests", None, p))
            .child(cache::note(TESTS_NOTE, p))
            .children(rows);
        Some(pane.into_any_element())
    }

    /// How much is thinking; none from a daemon that does not count it.
    fn thinking_pane(&self, p: &Palette) -> Option<AnyElement> {
        let thinking = self.shown.as_ref()?.proof.as_ref()?.thinking.as_ref()?;
        let numbers = thinking_numbers(thinking);
        if numbers.is_empty() && thinking.text.is_empty() {
            return None;
        }
        let stats = numbers
            .into_iter()
            .map(|(value, label)| parts::stat(value, label, theme::HEADING, None, p).flex_1().min_w_0());
        let body = v_flex()
            .px(theme::LG)
            .pb(theme::LG)
            .gap(theme::MD)
            .child(h_flex().w_full().items_start().gap(theme::LG).children(stats))
            .child(
                div()
                    .max_w(theme::READING_WIDTH)
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(thinking.text.clone()),
            );
        let pane = widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Thinking", None, p))
            .child(body);
        Some(pane.into_any_element())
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

/// What is known in one sentence, and the quiet words behind it, a paragraph each.
fn verdict(headline: &SharedString, detail: &[SharedString], p: &Palette) -> Div {
    let detail = detail.iter().filter(|text| !text.is_empty());
    v_flex()
        .w_full()
        .flex_none()
        .max_w(theme::READING_WIDTH)
        .gap(theme::XS)
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(
            div()
                .text_size(theme::MESSAGE)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(headline.clone()),
        )
        .children(detail.map(|text| div().child(text.clone())))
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
        let (holdout, causes) = (Some(self.holdout_pane(&p, cx)), Some(self.causes_pane(&p, cx)));
        let (ideas, thinking, starts) = (
            self.ideas_pane(&p, cx),
            self.thinking_pane(&p),
            self.starts_pane(&p, cx),
        );
        // Next to each other, both sides end at about the same height: the first card is the tall
        // one once it has numbers. Under each other, the tests follow what they are about.
        let (left, right) = match (ideas.is_some(), self.holdout.unknown) {
            (true, false) if pair.beside() => ([holdout, thinking, starts], [ideas, causes, None]),
            (true, _) => ([holdout, ideas, None], [thinking, causes, starts]),
            (false, true) => ([holdout, starts, None], [thinking, causes, None]),
            (false, false) => ([holdout, None, None], [thinking, causes, starts]),
        };
        sheet::sheet(
            "savings-page",
            [
                facts,
                pair.show(column(left.into_iter().flatten()), column(right.into_iter().flatten())),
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

    /// The status of `fixtures/status/<name>.json`.
    macro_rules! status {
        ($name:literal) => {
            crate::api::models::from_value::<Status>(
                &serde_json::from_str(include_str!(concat!("../../fixtures/status/", $name, ".json"))).unwrap(),
            )
        };
    }

    fn cells(line: &HoldoutLine) -> [&str; 5] {
        [
            &line.metric,
            &line.with_argus,
            &line.held_out,
            &line.difference,
            &line.interval,
        ]
        .map(|text| text.as_ref())
    }

    #[test]
    fn a_daemon_without_a_proof_has_the_old_table_and_no_tests() {
        let status = status!("no-proof");
        assert!(status.proof.is_none());
        assert!(idea_lines(&status).is_empty());
        let lines = holdout_lines(&status.holdout);
        assert_eq!((lines.per, lines.rows.len(), lines.unknown), ("Per session", 7, false));
        assert_eq!(lines.headline, "", "the table speaks for itself");
        assert_eq!(
            cells(&lines.rows[0]),
            ["Input", "48,211", "51,020", "-2,809", "-5,200 to -311"]
        );
    }

    #[test]
    fn nobody_held_out_is_said_in_words_without_an_empty_table() {
        let status = status!("proof-off");
        let lines = proof_lines(status.proof.as_ref().unwrap());
        assert!(lines.unknown);
        assert_eq!(lines.headline, "Not measured: no conversation is held out.");
        assert_eq!(lines.detail.len(), 1);
        assert_eq!(lines.note, "", "what cost is belongs to a table");
        assert!(
            lines.explained && lines.detail[0].contains("share held out"),
            "said once, by the daemon"
        );
        let ideas = idea_lines(&status);
        assert_eq!(
            ideas.iter().map(|line| (line.idea, line.mode)).collect::<Vec<_>>(),
            [(Idea::WorkingMap, Some("off")), (Idea::BatchReads, Some("off"))]
        );
        // A proof that says nothing, from a daemon in the middle of a change.
        let empty = proof_lines(&Proofs::default());
        assert_eq!((empty.headline.as_ref(), empty.detail.len()), (NO_NUMBERS, 0));
        assert!(!empty.explained);
    }

    #[test]
    fn typical_values_are_shown_before_there_is_a_difference() {
        let status = status!("proof-not-enough");
        let lines = proof_lines(status.proof.as_ref().unwrap());
        assert!(!lines.unknown);
        assert_eq!(lines.headline, "Not proven yet: 42 of about 225 conversations.");
        assert_eq!(
            lines.rows.iter().map(cells).collect::<Vec<_>>(),
            [
                ["Cost per message", "91,241", "96,110", "\u{2013}", ""],
                ["Cost per request", "9,312", "9,605", "\u{2013}", ""],
                ["Requests per message", "9.8", "10.2", "\u{2013}", ""],
                ["Tool output per request", "1,204", "1,311", "\u{2013}", ""],
            ]
        );
        assert!(
            !lines.reading.contains("interval"),
            "there is none to explain: {}",
            lines.reading
        );
        assert!(!lines.note.contains("other price weights"), "{}", lines.note);
        assert!(!lines.explained);
        assert!(lines.reading.contains("prove nothing"), "{}", lines.reading);
    }

    #[test]
    fn the_share_s_note_says_what_a_held_out_conversation_still_gets() {
        assert!(HOLDOUT_NOTE.starts_with("Share held out: "), "the setting has one name");
        assert!(HOLDOUT_NOTE.contains("templates for your requests are used in both groups"));
        assert!(HOLDOUT_NOTE.contains("\"Shorten what commands print\" works in both groups"));
    }

    #[test]
    fn a_blocked_test_says_why_and_keeps_its_mode() {
        let status = status!("tests-blocked");
        let ideas = idea_lines(&status);
        assert_eq!(
            ideas.iter().map(|line| line.mode).collect::<Vec<_>>(),
            [Some("trial"), Some("on")],
            "the modes stay what was chosen, and can be changed"
        );
        let proof = status.proof.as_ref().unwrap();
        for (line, verdict) in ideas
            .iter()
            .zip([&proof.working_map.verdict, &proof.batch_reads.verdict])
        {
            assert_eq!(verdict, "blocked");
            assert!(line.headline.contains("Add graph context"), "{}", line.headline);
        }
    }

    #[test]
    fn a_saving_has_its_interval_and_the_daemon_s_own_words() {
        let status = status!("proof-saves");
        let lines = proof_lines(status.proof.as_ref().unwrap());
        assert_eq!(
            lines.headline,
            "Argus saves 8.1% per message you type (between 3.0% and 13.0%)."
        );
        assert_eq!(lines.per, "Per conversation");
        assert_eq!(
            lines.rows.iter().map(|line| cells(line)[3]).collect::<Vec<_>>(),
            ["-8.1%", "-6.2%", "-2.0%", "-10.0%"]
        );
        assert_eq!(lines.rows[0].interval, "-13.0% to -3.0%");
        assert_eq!(lines.rows[2].interval, "-9.4% to +6.1%");
        assert!(
            lines.reading.contains("not exactly that of the two values") && !lines.reading.contains("prove nothing"),
            "{}",
            lines.reading
        );
        assert!(
            lines.reading.contains("only conversations with at least 10 requests"),
            "{}",
            lines.reading
        );
        assert!(lines.detail[0].starts_with("214 conversations with Argus against 31 held out"));
        assert_eq!(
            lines.note,
            "Cost counts an input token from the cache as 0.1, any other as 1 and an output token as 8. It is not \
             money. With other price weights: -7.4% per message, -5.8% per request."
        );
        let ideas = idea_lines(&status);
        assert_eq!((ideas[0].mode, ideas[1].mode), (Some("shadow"), Some("trial")));
        assert_eq!(ideas[1].headline, "Not proven yet: 14 of about 130 conversations.");
    }

    #[test]
    fn thinking_has_its_row_and_its_numbers_where_the_daemon_counts_it() {
        let status = status!("thinking");
        let proof = status.proof.as_ref().unwrap();
        let lines = proof_lines(proof);
        assert_eq!(lines.rows.len(), 5);
        assert_eq!(
            cells(&lines.rows[4]),
            ["Thinking per message", "4,980", "5,311", "-5.9%", "-14.8% to +3.9%"]
        );
        assert!(lines.reading.contains("part of the cost already"), "{}", lines.reading);
        let numbers = thinking_numbers(proof.thinking.as_ref().unwrap());
        let words = |numbers: &[(String, String)]| -> Vec<String> {
            numbers
                .iter()
                .map(|(value, label)| format!("{value} {label}"))
                .collect()
        };
        assert_eq!(
            words(&numbers),
            [
                "6,180,400 tokens in 30 days",
                "31% of the output",
                "5% of the cost, calculated",
                "5,194 per message you type",
            ]
        );
        // Counted, but no message was typed and no price is known.
        let partly = thinking_numbers(&Thinking {
            window_days: 1,
            tokens: 40,
            share_of_output: Some(0.),
            ..Default::default()
        });
        assert_eq!(
            words(&partly),
            [
                "40 tokens in 1 day",
                "0% of the output",
                "\u{2013} of the cost, calculated",
                "\u{2013} per message you type",
            ]
        );
        // Nothing counted yet: the daemon's sentence alone.
        assert!(thinking_numbers(&Thinking::default()).is_empty());
        // An older daemon sends neither.
        let mut older = proof.clone();
        older.thinking = None;
        for arm in [&mut older.argus.treated, &mut older.argus.control] {
            arm.typical.remove(THINKING_PER_MESSAGE);
        }
        older.argus.effects.retain(|e| e.metric != THINKING_PER_MESSAGE);
        let lines = proof_lines(&older);
        assert!(
            lines.rows.len() == 4 && !lines.reading.contains("Thinking"),
            "{}",
            lines.reading
        );
    }

    #[test]
    fn the_focus_line_is_a_test_like_reading_in_one_step() {
        let ideas = idea_lines(&status!("thinking"));
        let focus = &ideas[2];
        assert_eq!((focus.idea, focus.mode), (Idea::FocusLine, Some("trial")));
        assert_eq!(focus.headline, "Not proven yet: 23 of about 140 conversations.");
        assert!(focus.detail.starts_with("12 conversations with the line"));
        assert_eq!(
            Idea::FocusLine.labels(),
            Idea::BatchReads.labels(),
            "nothing to measure without it"
        );
    }

    #[test]
    fn an_interval_around_zero_shows_both_of_its_signs() {
        let status = status!("proof-unclear");
        let lines = proof_lines(status.proof.as_ref().unwrap());
        assert_eq!(status.proof.as_ref().unwrap().argus.verdict, "unclear");
        assert_eq!(cells(&lines.rows[0])[3..], ["-1.7%", "-9.2% to +6.4%"]);
        assert_eq!(cells(&lines.rows[2])[3..], ["0.0%", "-7.4% to +8.1%"], "not -0.0%");
        assert_eq!(cells(&lines.rows[3])[3..], ["+0.7%", "-6.0% to +7.9%"]);
    }

    #[test]
    fn a_test_of_the_map_says_what_its_numbers_mean() {
        let status = status!("map-trial");
        let map = &status.proof.as_ref().unwrap().working_map;
        let trial = map.trial.as_ref().unwrap();
        assert_eq!((trial.with.windows, trial.without.windows), (14, 13));
        assert_eq!(trial.effects[1].difference, Some(-4210.5));
        assert_eq!(map.per_compaction.as_ref().unwrap().search_calls, Some(2.6));
        let ideas = idea_lines(&status);
        assert_eq!((ideas[0].idea, ideas[0].mode), (Idea::WorkingMap, Some("trial")));
        assert_eq!(ideas[0].headline.as_ref(), map.headline);
        assert!(ideas[0].detail.contains("not about cost as a whole"));
    }

    /// A daemon sends the settings it knows; one before the notes has no row for them.
    #[test]
    fn a_note_has_a_row_only_when_the_daemon_sends_its_setting() {
        let older = idea_lines(&status!("map-trial"));
        assert_eq!(older.len(), 2);
        let status: Status = crate::api::models::from_value(&serde_json::json!({
            "settings": { "profile_notes": "shadow", "duplicate_notes": "trial" },
            "profile_notes": { "asked": 3, "headline": "3 messages about speed; 2 would have got a text.",
                               "detail": "Looking took 1.2 ms on average." },
            "duplicate_notes": { "headline": "No function like an old one yet.", "detail": "" }
        }));
        let lines = idea_lines(&status);
        assert_eq!(
            lines
                .iter()
                .map(|l| (l.idea, l.mode, l.headline.as_ref(), l.detail.as_ref()))
                .collect::<Vec<_>>(),
            [
                (
                    Idea::Profiles,
                    Some("shadow"),
                    "3 messages about speed; 2 would have got a text.",
                    "Looking took 1.2 ms on average."
                ),
                (Idea::Duplicates, Some("trial"), "No function like an old one yet.", ""),
            ]
        );
    }

    #[test]
    fn a_mode_is_sent_alone_and_in_the_daemon_s_words() {
        for idea in Idea::ALL {
            assert_eq!(idea.modes().len(), idea.labels().len(), "{idea:?}");
        }
        let sent = |idea: Idea, label: &str| {
            let ix = idea.labels().iter().position(|known| *known == label).unwrap();
            serde_json::to_string(&idea.patch(idea.modes()[ix])).unwrap()
        };
        assert_eq!(sent(Idea::WorkingMap, "Measure"), r#"{"working_map":"shadow"}"#);
        assert_eq!(sent(Idea::WorkingMap, "Test"), r#"{"working_map":"trial"}"#);
        assert_eq!(sent(Idea::BatchReads, "Test"), r#"{"batch_reads":"trial"}"#);
        assert_eq!(sent(Idea::FocusLine, "On"), r#"{"focus_line":"on"}"#);
        assert_eq!(sent(Idea::Profiles, "Off"), r#"{"profile_notes":"off"}"#);
        assert_eq!(sent(Idea::Tables, "On"), r#"{"table_notes":"on"}"#);
        assert_eq!(sent(Idea::Duplicates, "Measure"), r#"{"duplicate_notes":"shadow"}"#);
        // A word of a newer daemon selects nothing, and is not shown as "Off".
        let mut status = status!("map-trial");
        status.settings.working_map = "half".into();
        assert_eq!(idea_lines(&status)[0].mode, None);
        // The settings can be there before the verdicts are.
        status.proof = None;
        assert!(
            idea_lines(&status)
                .iter()
                .all(|line| line.headline.is_empty() && line.detail.is_empty())
        );
    }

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
        assert_eq!(holdout_lines(&Holdout::default()).detail.len(), 2, "no note to add");
    }

    #[test]
    fn a_holdout_without_a_number_says_when_they_appear() {
        let mut h = Holdout {
            note: Some("not enough sessions".into()),
            ..Default::default()
        };
        let empty = holdout_lines(&h);
        assert!(empty.unknown);
        assert_eq!(empty.headline, NO_NUMBERS);
        assert_eq!(empty.detail.len(), 3);
        assert!(empty.detail[1].contains("The share is 0 now"));
        assert_eq!(
            empty.detail[2],
            "Not enough sessions: each arm needs 30 sessions of the last 30 days."
        );
        h.share = 0.1;
        assert_eq!(holdout_lines(&h).detail.len(), 2, "sessions are being held out");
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
        // The longest metric takes 142 px next to its padding: it is not cut where two cards
        // only just stand next to each other.
        let names = PROOF_METRICS.iter().chain(&METRICS).map(|(_, name)| name.len());
        assert_eq!(names.max(), Some("Tool output per request".len()));
        assert!(HoldoutTable::COLS[0].width >= 142. + 20.);
        // Both groups have the same room, and 13,129,048 (71 px) is not cut in either.
        assert_eq!(HoldoutTable::COLS[1].width, HoldoutTable::COLS[2].width);
        assert!(HoldoutTable::COLS[2].width >= 71. + 20.);
        // The narrowest card of a pair, and the page in the smallest window.
        assert_fits(HoldoutTable::COLS, HALF);
        assert_fits(Causes::COLS, HALF);
        assert_fits(Starts::COLS, HALF);
        assert_fits(BreakTable::COLS, theme::PAGE_MIN);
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
        assert_eq!(footer, "An estimate. Weights are relative.");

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
    }
}

//! Dashboard: the token numbers (DESIGN.md section 2). The numbers of the chosen range first, then
//! a year of days over the whole width, the year in weeks next to the range in bars, and two
//! columns of cards: the last seven days and the projects, the token mix, the models and the
//! sessions. In a narrow window everything stands under each other.
//!
//! The numbers come from `GET usage/series`, the lists from Live and the project list. The rows of
//! the lists are made when their data changes. The list of projects is as long as it takes for
//! both columns to end at the same height ([`rows_to_level`]).

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::charts::{self, WeekGrid, Year};
use super::live::LiveData;
use super::projects::data::{Remote, load};
use super::projects::sessions::session_title;
use super::projects::style;
use super::reader::context_bar;
use super::sheet::{self, Fact};
use super::{cache, icons, parts, rules, widgets};
use crate::api::models::Proofs;
use crate::api::projects::{
    LiveSession, ModelUse, Project, ProjectsResponse, UsageBucket, UsageSeries, usage_series_path,
};
use crate::state::{AppState, Connection, ConvKind};
use crate::theme::{self, Palette};

/// How often the numbers are asked for while the page is shown.
const EVERY: Duration = Duration::from_secs(15);
/// The year is asked for once in this many rounds.
const YEAR_EVERY: u32 = 20;
/// Rows of a list: models, running sessions, and projects where nothing stands next to them.
const ROWS: usize = 6;
/// Projects listed next to the other column, at least and at most.
const PROJECTS: (usize, usize) = (4, 20);

/// Cards stand in two columns from this content width on.
const TWO_COLUMNS: f32 = 980.;
/// What a card takes from the width of its content: two lines and [`theme::LG`] on both sides.
const CARD_SIDES: f32 = 34.;
/// Heights: a card without its content, its quiet sentence, a row of numbers, a row of a list, a
/// row of a session.
const CARD: f32 = 62.;
const SENTENCE: f32 = 30.;
const NUMBERS: f32 = 67.;
const ROW: f32 = 24.;
const SESSION: f32 = 44.;
/// Heights of the numbers at the top, the map of days, and the pictures in bars, while they are
/// on their way.
const WAITING: [f32; 3] = [107., 260., 232.];

/// The ranges: wire value, label, and the words in a sentence.
const RANGES: [(&str, &str, &str); 3] = [
    ("24h", "24 hours", "the last 24 hours"),
    ("7d", "7 days", "the last 7 days"),
    ("30d", "30 days", "the last 30 days"),
];

/// What the models are ranked by: the name and the number.
type Measure = (&'static str, fn(&ModelUse) -> i64);
const MEASURES: [Measure; 4] = [
    ("Tokens", |m| m.input + m.output),
    ("Cached", |m| m.cached),
    ("Output", |m| m.output),
    ("Thinking", |m| m.reasoning),
];

/// The first number: its label, its value, a few words on it, and the sentence under the page title.
#[derive(Debug, PartialEq, Eq)]
struct Hero {
    label: &'static str,
    value: String,
    note: String,
    line: String,
}

/// The words for a range in a sentence.
fn words(range: &str) -> &'static str {
    RANGES
        .iter()
        .find(|(value, ..)| *value == range)
        .map_or("this time", |(_, _, words)| words)
}

/// Net tokens Argus kept out of requests. When the graph context it added was larger than what it
/// removed, the number says so instead of hiding it.
fn hero(totals: &UsageBucket, range: &str) -> Hero {
    let when = words(range);
    if totals.requests == 0 && totals.input == 0 {
        return Hero {
            label: "Tokens saved",
            value: "0".into(),
            note: String::new(),
            line: format!("No Codex requests in {when}"),
        };
    }
    // What the input would have been without Argus.
    let before = totals.input + totals.saved;
    let input = style::compact(totals.input);
    let share = |tokens: i64, word: &str| match before {
        ..=0 => String::new(),
        _ => format!("{} {word} input", widgets::pct(tokens, before)),
    };
    if totals.saved < 0 {
        return Hero {
            label: "Tokens added",
            value: style::compact(-totals.saved),
            note: share(-totals.saved, "more"),
            line: format!("Argus added more than it removed in {when} · {input} input"),
        };
    }
    Hero {
        label: "Tokens saved",
        value: style::compact(totals.saved),
        note: share(totals.saved, "less"),
        line: format!(
            "{} of the {} input Codex would have sent in {when}",
            widgets::pct(totals.saved, before),
            style::compact(before)
        ),
    }
}

/// What the saved tokens come to in cost, when the daemon counts it: over its own days, not the
/// chosen range, so the words name them.
fn cost_line(proofs: &Proofs) -> Option<String> {
    let calculated = proofs.calculated.as_ref()?;
    if calculated.removed_once == 0 && calculated.added_once == 0 {
        return None;
    }
    // Of everything that went through Argus; the other share leaves the held-out sessions out.
    let share = calculated.share_of_all.or(calculated.share)?;
    let days = [calculated.window_days, proofs.window_days]
        .into_iter()
        .find(|days| *days > 0)?;
    let percent = widgets::to_fixed(share.abs() * 100., 1);
    let templates = match calculated.prompts_note.as_deref() {
        Some("") => String::new(),
        Some(note) => format!(". {note}"),
        None if calculated.prompts_counted => String::new(),
        None => " without the templates for your requests".into(),
    };
    let when = format!("in the last {}, calculated{templates}", widgets::counted(days, "day"));
    Some(match percent.as_str() {
        "0.0" => format!("Tokens saved: about 0% of cost {when}"),
        _ if share < 0. => format!("Tokens added: about {percent}% more cost {when}"),
        _ => format!("Tokens saved: about {percent}% of cost {when}"),
    })
}

/// The numbers over the page: label, value and a few words.
fn numbers(totals: &UsageBucket, range: &str) -> [(&'static str, String, String); 5] {
    let (t, hero) = (totals, hero(totals, range));
    let note = |known: bool, words: String| if known { words } else { String::new() };
    [
        (hero.label, hero.value, hero.note),
        (
            "Cached input",
            widgets::pct(t.cached, t.input),
            note(t.input > 0, format!("{} tokens", style::compact(t.cached))),
        ),
        (
            "Input",
            style::compact(t.input),
            note(
                t.input > 0,
                format!("{} not cached", style::compact((t.input - t.cached).max(0))),
            ),
        ),
        (
            "Output",
            style::compact(t.output),
            note(
                t.output > 0,
                format!("{} thinking", widgets::pct(t.reasoning, t.output)),
            ),
        ),
        (
            "Requests",
            widgets::n(t.requests),
            note(
                t.requests > 0,
                format!("{} input each", style::compact(t.input / t.requests.max(1))),
            ),
        ),
    ]
}

/// A number next to the one of the week before: the words, and whether it went up.
fn change(now: i64, before: i64) -> (String, bool) {
    if before <= 0 {
        return match now {
            0 => ("No activity".into(), false),
            _ => ("New this week".into(), true),
        };
    }
    match widgets::js_round((now - before) as f64 * 100. / before as f64) as i64 {
        0 => ("Same as last week".into(), false),
        percent => (format!("{percent:+}%"), percent > 0),
    }
}

/// The models that used tokens, ranked by a measure. One without tokens of this kind stays with
/// its 0, so the card keeps its height while its measures are stepped through.
fn ranked(models: &[ModelUse], value: fn(&ModelUse) -> i64) -> Vec<(&ModelUse, i64)> {
    let mut models: Vec<_> = models
        .iter()
        .filter(|m| m.input + m.output > 0)
        .map(|m| (m, value(m)))
        .collect();
    models.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    models.truncate(ROWS);
    models
}

// ------------------------------------------------------------------------------------------
// Widths and heights
// ------------------------------------------------------------------------------------------

/// Widths of the page and of one of its two columns, in a window with `room` px for them. The page
/// takes all of them, with the sidebar hidden too: nothing is left empty at the right.
fn widths(room: f32, wide: bool) -> (f32, f32) {
    let page = room;
    let column = if wide {
        ((page - f32::from(theme::LG)) / 2.).floor()
    } else {
        page
    };
    (page, column)
}

/// Width of the names in front of the bars of a list in a card `card` px wide.
fn name_width(card: f32) -> f32 {
    ((card - CARD_SIDES) * 0.4).clamp(150., 240.)
}

/// Height of cards under each other.
fn height(cards: &[f32]) -> f32 {
    cards.iter().sum::<f32>() + f32::from(theme::LG) * cards.len().saturating_sub(1) as f32
}

/// Height of the right column: the token mix, `models` models and `sessions` sessions. An empty
/// list has one line.
fn right_height(usage: bool, models: usize, sessions: usize) -> f32 {
    let live = CARD + SENTENCE + if sessions == 0 { ROW } else { SESSION * sessions as f32 };
    if usage {
        let models = CARD + ROW * models.max(1) as f32;
        height(&[CARD + SENTENCE + NUMBERS, models, live])
    } else {
        live
    }
}

/// Projects to list so that the left column, under the last seven days when `week` is there, ends
/// where the right one does.
fn rows_to_level(right: f32, week: bool) -> usize {
    let list = CARD + SENTENCE;
    let left = if week {
        height(&[CARD + SENTENCE + NUMBERS, list])
    } else {
        list
    };
    let rows = ((right - left) / ROW).round().max(0.) as usize;
    rows.clamp(PROJECTS.0, PROJECTS.1)
}

// ------------------------------------------------------------------------------------------
// Rows
// ------------------------------------------------------------------------------------------

/// A project with Codex sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectRow {
    id: SharedString,
    name: SharedString,
    sessions: i64,
    worktrees: i64,
    last_activity: i64,
}

/// The projects with the most sessions first; deleted folders are left out.
fn project_rows<'a>(projects: impl IntoIterator<Item = &'a Project>) -> Vec<ProjectRow> {
    let mut rows: Vec<ProjectRow> = projects
        .into_iter()
        .filter(|project| !project.missing && project.sessions > 0)
        .map(|project| ProjectRow {
            id: project.id.clone().into(),
            name: project.name.clone().into(),
            sessions: project.sessions,
            worktrees: project.worktrees,
            last_activity: project.last_activity,
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.sessions));
    rows.truncate(PROJECTS.1);
    rows
}

/// A session that was just active.
#[derive(Debug, Clone, PartialEq)]
struct SessionRow {
    id: SharedString,
    title: SharedString,
    live: style::Live,
    /// The project and the state.
    line: SharedString,
    project: Option<SharedString>,
    context_fill: Option<f64>,
}

fn session_row(session: &LiveSession) -> SessionRow {
    let (live, word) = style::session_live(&session.status);
    let line = match &session.project {
        Some(project) => format!("{project} · {word}"),
        None => word.to_string(),
    };
    SessionRow {
        id: session.id.clone().into(),
        title: session_title(&session.title),
        live,
        line: line.into(),
        project: session.project_id.clone().map(SharedString::from),
        context_fill: session.context_fill,
    }
}

/// The Dashboard's first page (`Section::Overview`).
pub struct OverviewView {
    state: Entity<AppState>,
    live: Entity<LiveData>,
    range: usize,
    measure: usize,
    series: Remote<UsageSeries>,
    /// The last numbers that arrived: shown until those of another range are here.
    shown: Option<Arc<UsageSeries>>,
    year_series: Remote<UsageSeries>,
    year: Option<Year>,
    /// The project list the rows were made from.
    seen: Option<Arc<ProjectsResponse>>,
    projects: Vec<ProjectRow>,
    sessions: Vec<SessionRow>,
    poll: Option<Task<()>>,
    engine_was_away: bool,
    _subscriptions: Vec<Subscription>,
}

impl OverviewView {
    /// Entry point (see `ui/mod.rs`); `live` is shared with the Live page.
    pub fn new(state: Entity<AppState>, live: Entity<LiveData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| {
                this.follow(cx);
                this.sync_projects(cx);
                cx.notify();
            }),
            cx.observe(&live, |this, _, cx| {
                this.sync_sessions(cx);
                cx.notify();
            }),
        ];
        let mut view = Self {
            state,
            live,
            range: 2,
            measure: 0,
            series: Remote::default(),
            shown: None,
            year_series: Remote::default(),
            year: None,
            seen: None,
            projects: Vec::new(),
            sessions: Vec::new(),
            poll: None,
            engine_was_away: false,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view.sync_projects(cx);
        view.sync_sessions(cx);
        view
    }

    /// Makes the rows of the projects again when there is a new list.
    fn sync_projects(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let same = match (&self.seen, &state.projects) {
            (Some(seen), Some(now)) => Arc::ptr_eq(seen, now),
            (None, None) => true,
            _ => false,
        };
        if !same {
            (self.projects, self.seen) = (project_rows(state.projects_at_hand()), state.projects.clone());
        }
    }

    fn sync_sessions(&mut self, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        self.sessions = live
            .live
            .iter()
            .flat_map(|live| live.sessions.iter().take(ROWS))
            .map(session_row)
            .collect();
    }

    /// Asks for the numbers while the page is on screen.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let (shown, connection) = {
            let state = self.state.read(cx);
            (state.shows_dashboard(), state.connection)
        };
        // Once the engine answers again, the page begins anew: its next round can be minutes away.
        let is_back = self.engine_was_away && connection == Connection::Up;
        self.engine_was_away = connection == Connection::Down || self.engine_was_away && !is_back;
        if !shown || is_back {
            self.poll = None;
        }
        if shown && self.poll.is_none() {
            self.poll = Some(cx.spawn(async move |weak, cx| {
                for round in 0u32.. {
                    let asked = weak.update(cx, |this, cx| {
                        this.load(cx);
                        if round % YEAR_EVERY == 0 {
                            this.load_year(cx);
                        }
                    });
                    if asked.is_err() {
                        return;
                    }
                    cx.background_executor().timer(EVERY).await;
                }
            }));
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        load(
            self,
            cx,
            client,
            usage_series_path(RANGES[self.range].0),
            |v| &mut v.series,
            |v, _| {
                if v.series.value.is_some() {
                    v.shown = v.series.value.clone();
                }
            },
        );
    }

    /// An older daemon has no `1y`: the pictures of the year are then left out.
    fn load_year(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        load(
            self,
            cx,
            client,
            usage_series_path("1y"),
            |v| &mut v.year_series,
            |v, _| {
                if let Some(series) = &v.year_series.value {
                    v.year = Year::new(series).filter(Year::has_activity);
                }
            },
        );
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        self.load_year(cx);
        self.state.update(cx, |s, cx| s.refresh(cx));
    }

    fn choose(&mut self, range: usize, cx: &mut Context<Self>) {
        if range < RANGES.len() && range != self.range {
            self.range = range;
            self.load(cx);
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- parts

    /// `inset`: where the page begins, so that its title stands over it in a very wide window.
    fn header(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (view, refresh) = (cx.entity(), cx.entity());
        let line = match &self.shown {
            Some(series) => hero(&series.totals, &series.range).line,
            None => String::new(),
        };
        parts::page_header(
            "Dashboard",
            line,
            vec![
                parts::segmented(
                    "overview-range",
                    RANGES.map(|(_, label, _)| label.into()).into(),
                    Some(self.range),
                    move |ix, _, cx| view.update(cx, |this, cx| this.choose(ix, cx)),
                ),
                parts::refresh_button("overview-refresh", false, move |_, _, cx| {
                    refresh.update(cx, |this, cx| this.refresh(cx))
                }),
            ],
            p,
        )
        .into_any_element()
    }

    fn numbers(&self, series: &UsageSeries, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let facts = numbers(&series.totals, &series.range)
            .into_iter()
            .map(|(label, value, note)| Fact::new(label, value).note(note))
            .collect();
        let status = self.state.read(cx).status.clone();
        let cost = status.as_ref().and_then(|s| cost_line(s.proof.as_ref()?));
        let all_time = status.and_then(|s| {
            let (removed, added) = (s.annuity.removed_tokens_sent, s.annuity.added_tokens_sent);
            (removed > 0 || added > 0).then(|| {
                format!(
                    "Since the first run: {} removed from requests, {} added (graph context and templates)",
                    style::compact(removed),
                    style::compact(added)
                )
            })
        });
        v_flex()
            .w_full()
            .flex_none()
            .gap(theme::SM)
            .child(sheet::facts(facts, p))
            .children(cost.into_iter().chain(all_time).map(|line| {
                // It wraps in a narrow window: what the number leaves out stands at its end.
                div().w_full().text_size(theme::LABEL).text_color(p.dim).child(line)
            }))
            .into_any_element()
    }

    /// The year by day, the year by week and the range in bars. The weeks stand next to the range
    /// in a wide window, and under their days in a narrow one.
    fn pictures(
        &self,
        series: &UsageSeries,
        usage: bool,
        (page, column): (f32, f32),
        wide: bool,
        p: &Palette,
    ) -> Vec<AnyElement> {
        let range = (usage && !series.buckets.is_empty()).then(|| range_bars(series, p));
        let Some(year) = &self.year else {
            if !self.year_series.is_first_load() {
                return range.into_iter().collect();
            }
            // Their places are kept, so that nothing moves when the year is here.
            let weeks = block(WAITING[2]);
            return match range {
                Some(range) => vec![block(WAITING[1]), beside(weeks, range, wide)],
                None => vec![block(WAITING[1]), weeks],
            };
        };
        let days = card(
            "Activity",
            "",
            None,
            charts::day_map(year, WeekGrid::fit(page - CARD_SIDES, charts::DAY_NAMES), p),
            p,
        );
        let (width, left) = match range {
            Some(_) if wide => (column, 0.),
            _ => (page, charts::DAY_NAMES),
        };
        let caption = match year.cached_this_week() {
            Some(share) => format!("{share} of this week's input came from the cache"),
            None => String::new(),
        };
        let bars = charts::week_bars(year, WeekGrid::fit(width - CARD_SIDES, left), p);
        let weeks = card("Over time", caption, None, bars, p);
        match range {
            Some(range) => vec![days, beside(weeks, range, wide)],
            None => vec![days, weeks],
        }
    }

    fn models(&self, series: &UsageSeries, width: f32, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (name, value) = MEASURES[self.measure % MEASURES.len()];
        let models = ranked(&series.by_model, value);
        let most = models.first().map_or(1, |(_, n)| *n).max(1);
        let view = cx.entity();
        let arrows = parts::arrows(
            "overview-models",
            name,
            move |by, _, cx| {
                view.update(cx, |this, cx| {
                    this.measure = this.measure.wrapping_add_signed(by + MEASURES.len() as isize) % MEASURES.len();
                    cx.notify();
                })
            },
            p,
        );
        let none = models
            .is_empty()
            .then(|| quiet(format!("No model was used in {}", words(&series.range)), p));
        let rows = models.into_iter().enumerate().map(|(ix, (model, n))| {
            let used = UsageBucket {
                input: model.input,
                cached: model.cached,
                output: model.output,
                reasoning: model.reasoning,
                ..Default::default()
            };
            let name = model.model.clone();
            parts::bar_row(
                None,
                name.clone(),
                style::compact(n),
                n as f32 / most as f32,
                px(name_width(width)),
                p,
            )
            .id(("overview-model", ix))
            .tooltip(charts::tip(&used, move |_| name.clone()))
        });
        card("Models", "", Some(arrows), v_flex().children(none).children(rows), p)
    }

    /// The first `rows` projects.
    fn projects(&self, rows: usize, width: f32, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let most = self.projects.first().map_or(1, |project| project.sessions).max(1);
        let none = self.projects.is_empty().then(|| {
            let state = self.state.read(cx);
            let words = match (&state.projects, &state.projects_error) {
                (Some(_), _) => "No project with Codex sessions yet",
                (None, Some(_)) => "The projects are not available",
                (None, None) => "Loading the projects",
            };
            quiet(words, p)
        });
        let rows = self.projects.iter().take(rows).map(|project| {
            let (state, id, hover) = (self.state.clone(), project.id.clone(), p.hover);
            let tip = project.clone();
            parts::bar_row(
                Some(icons::folder().size(px(14.)).text_color(p.dim).into_any_element()),
                project.name.clone(),
                widgets::n(project.sessions),
                project.sessions as f32 / most as f32,
                px(name_width(width)),
                p,
            )
            .id(SharedString::from(format!("overview-project-{id}")))
            .mx(px(-6.))
            .px(px(6.))
            .rounded(theme::RADIUS_BUTTON)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |window, cx| {
                let worktrees = widgets::counted(tip.worktrees, "worktree");
                let seen = widgets::ago(tip.last_activity, widgets::unix_now());
                Tooltip::new(SharedString::from(format!(
                    "{}\n{worktrees} · last used {seen}",
                    tip.name
                )))
                .build(window, cx)
            })
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_project_sessions(id.clone(), cx)))
        });
        last_card("Projects", v_flex().children(none).children(rows), p)
    }

    fn live_now(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let none = self.sessions.is_empty().then(|| {
            let live = self.live.read(cx);
            let words = match (&live.live, &live.error) {
                (Some(_), _) => "No session is active right now",
                (None, Some(_)) => "The sessions are not available",
                (None, None) => "Loading the sessions",
            };
            quiet(words, p)
        });
        last_card(
            "Live now",
            v_flex()
                .children(none)
                .children(self.sessions.iter().map(|session| self.live_row(session, p))),
            p,
        )
    }

    /// Two lines: the title has the width, the project and the state stand under it.
    fn live_row(&self, session: &SessionRow, p: &Palette) -> AnyElement {
        let (state, id, hover) = (self.state.clone(), session.id.clone(), p.hover);
        let project = session.project.clone();
        let title = session.title.clone();
        h_flex()
            .id(SharedString::from(format!("overview-live-{id}")))
            .h(px(SESSION))
            .flex_none()
            .mx(px(-6.))
            .px(px(6.))
            .gap(theme::ICON_GAP)
            .rounded(theme::RADIUS_BUTTON)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    let home = s.home_of(project.as_deref());
                    s.go(
                        |place| {
                            place.show_conversations(ConvKind::Live);
                            place.hold(&home);
                            place.live = Some(id.clone());
                        },
                        cx,
                    )
                })
            })
            .child(h_flex().flex_none().w(px(15.)).justify_center().child(style::dot(
                SharedString::from(format!("overview-live-dot-{}", session.id)),
                session.live,
                style::DOT,
                p,
            )))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(theme::CAPTION)
                            .child(session.title.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(session.line.clone()),
                    ),
            )
            .children(session.context_fill.map(|fill| {
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(context_bar(fill, p))
            }))
            .into_any_element()
    }

    /// Before the first numbers: the error, or the page in its final shape.
    fn waiting(&self, wide: bool, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        if let Some(error) = &self.series.error {
            let retry = Button::new("overview-retry")
                .label("Try again")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            let words = parts::placeholder(
                icons::chart(),
                "The token numbers are not available",
                error.clone(),
                Some(retry.into_any_element()),
                p,
            );
            return vec![
                widgets::pane(p)
                    .w_full()
                    .flex_none()
                    .p(theme::XXL)
                    .child(words)
                    .into_any_element(),
            ];
        }
        let [numbers, days, bars] = WAITING.map(block);
        vec![numbers, days, beside(bars, block(WAITING[2]), wide)]
    }
}

/// The place of something on its way.
fn block(height: f32) -> AnyElement {
    Skeleton::new()
        .w_full()
        .flex_none()
        .h(px(height))
        .rounded(theme::RADIUS_CARD)
        .into_any_element()
}

/// Parts under each other.
fn stack(parts: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    v_flex()
        .w_full()
        .flex_none()
        .gap(theme::LG)
        .children(parts)
        .into_any_element()
}

/// Two halves of the page, or one under the other. [`sheet::Pair`] would share the whole window,
/// which can be wider than this page.
fn beside(left: AnyElement, right: AnyElement, wide: bool) -> AnyElement {
    if !wide {
        return stack([left, right]);
    }
    h_flex()
        .w_full()
        .flex_none()
        .items_start()
        .gap(theme::LG)
        .children([left, right].map(|half| div().flex_1().min_w_0().child(half)))
        .into_any_element()
}

/// Two stacks side by side that end at the same height: a last card that may grow ([`last_card`])
/// takes what its stack is shorter than the other one.
fn columns(left: impl IntoIterator<Item = AnyElement>, right: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    let half = |parts: Vec<AnyElement>| v_flex().flex_1().min_w_0().gap(theme::LG).children(parts);
    div()
        .flex()
        .w_full()
        .flex_none()
        .gap(theme::LG)
        .child(half(left.into_iter().collect()))
        .child(half(right.into_iter().collect()))
        .into_any_element()
}

/// A [`card`] that reaches down to the end of its column.
fn last_card(title: &'static str, body: impl IntoElement, p: &Palette) -> AnyElement {
    pane(title, "", None, body, p).flex_grow(1.).into_any_element()
}

/// A card: its name, a quiet sentence, something on the right, and what is in it.
fn card(
    title: &'static str,
    caption: impl Into<SharedString>,
    right: Option<AnyElement>,
    body: impl IntoElement,
    p: &Palette,
) -> AnyElement {
    pane(title, caption, right, body, p).into_any_element()
}

fn pane(
    title: &'static str,
    caption: impl Into<SharedString>,
    right: Option<AnyElement>,
    body: impl IntoElement,
    p: &Palette,
) -> Div {
    let caption: SharedString = caption.into();
    widgets::pane(p)
        .w_full()
        .flex_none()
        .child(widgets::section_header(title, right, p))
        .when(!caption.is_empty(), |s| s.child(cache::note(caption, p)))
        .child(div().w_full().flex_none().px(theme::LG).pb(theme::LG).child(body))
}

/// The one line of a list without rows.
fn quiet(words: impl Into<SharedString>, p: &Palette) -> AnyElement {
    h_flex()
        .h(px(ROW))
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(words.into())
        .into_any_element()
}

/// The last seven days next to the seven before.
fn week(year: &Year, p: &Palette) -> AnyElement {
    let (now, before) = year.last_weeks();
    let stat = |label: &'static str, now: i64, before: i64, value: String| {
        let (words, up) = change(now, before);
        let color = if up { p.accent } else { p.dim };
        parts::stat(value, label, theme::HEADING, Some((words.into(), color)), p)
            .flex_1()
            .min_w_0()
    };
    let stats = [
        stat(
            "Tokens saved",
            now.saved.max(0),
            before.saved,
            style::compact(now.saved),
        ),
        stat("Tokens", now.tokens, before.tokens, style::compact(now.tokens)),
        stat("Requests", now.requests, before.requests, widgets::n(now.requests)),
        stat(
            "Active days",
            now.active_days,
            before.active_days,
            widgets::n(now.active_days),
        ),
    ];
    card(
        "Last 7 days",
        "",
        None,
        h_flex().items_start().gap(theme::SM).children(stats),
        p,
    )
}

/// The bars of the chosen range.
fn range_bars(series: &UsageSeries, p: &Palette) -> AnyElement {
    let hourly = series.bucket == "hour";
    let top = charts::peak(series).map(|ix| charts::slot_name(series.buckets[ix].t, hourly));
    let caption = match top {
        Some(top) if hourly => format!("Most tokens around {top}"),
        Some(top) => format!("Most tokens on {top}"),
        None => format!("No tokens in {}", words(&series.range)),
    };
    let title = if hourly { "By hour" } else { "By day" };
    card(title, caption, None, charts::bars(series, p), p)
}

/// One bar for the kinds of tokens, and their numbers under it. As high as [`week`], which stands
/// next to it.
fn mix(series: &UsageSeries, p: &Palette) -> AnyElement {
    let parts = charts::mix_parts(&series.totals);
    let total: i64 = parts.iter().map(|(_, n)| n).sum();
    let kinds = parts.iter().zip(p.mix).map(|((name, count), color)| {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                charts::key(color, *name)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .whitespace_nowrap(),
            )
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .text_size(theme::CAPTION)
                    .font_features(theme::tabular())
                    .child(widgets::pct(*count, total))
                    .child(div().text_color(p.dim).child(style::compact(*count))),
            )
    });
    card(
        "Token mix",
        "",
        None,
        v_flex()
            .gap(theme::LG)
            .child(charts::mix_bar(&parts, 12., p))
            .child(h_flex().items_start().gap(theme::SM).children(kinds)),
        p,
    )
}

impl Render for OverviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let room = rules::content_width(window, cx);
        let wide = room >= TWO_COLUMNS;
        let (page, column) = widths(room, wide);
        let series = self.shown.clone();
        let has_year = self.year.is_some() || self.year_series.is_first_load();
        // Someone who has not used Codex yet sees no empty pictures.
        let used = series
            .as_ref()
            .filter(|s| has_year || s.totals.requests > 0 || charts::peak(s).is_some());
        let mut parts = match &series {
            Some(series) => {
                let mut parts = vec![self.numbers(series, &p, cx)];
                parts.extend(self.pictures(series, used.is_some(), (page, column), wide, &p));
                parts
            }
            None => self.waiting(wide, &p, cx),
        };
        let week = (has_year && series.is_some()).then(|| match &self.year {
            Some(year) => week(year, &p),
            None => block(CARD + SENTENCE + NUMBERS),
        });
        let mix = used.map(|series| mix(series, &p));
        let models = used.map(|series| self.models(series, column, &p, cx));
        let live = self.live_now(&p, cx);
        parts.push(if wide {
            let count = used.map_or(0, |series| ranked(&series.by_model, MEASURES[0].1).len());
            let right = right_height(used.is_some(), count, self.sessions.len());
            let projects = self.projects(rows_to_level(right, week.is_some()), column, &p, cx);
            columns(
                week.into_iter().chain([projects]),
                mix.into_iter().chain(models).chain([live]),
            )
        } else {
            let projects = self.projects(ROWS, column, &p, cx);
            stack(week.into_iter().chain(mix).chain(models).chain([projects, live]))
        });
        let body = v_flex().w(px(page)).flex_none().gap(theme::LG).children(parts);
        v_flex().size_full().child(self.header(&p, cx)).child(
            div()
                .flex_1()
                .min_h_0()
                .child(sheet::sheet("overview-page", [body.into_any_element()])),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::Calculated;

    fn totals(input: i64, saved: i64) -> UsageBucket {
        UsageBucket {
            requests: 5,
            input,
            saved,
            ..Default::default()
        }
    }

    #[test]
    fn the_hero_compares_with_what_would_have_been_sent() {
        let h = hero(&totals(750_000, 250_000), "7d");
        assert_eq!((h.label, h.value.as_str()), ("Tokens saved", "250K"));
        assert_eq!(h.note, "25% less input");
        assert_eq!(h.line, "25% of the 1M input Codex would have sent in the last 7 days");
    }

    #[test]
    fn the_hero_says_when_argus_added_more_than_it_removed() {
        let h = hero(&totals(1_000_000, -42_000), "24h");
        assert_eq!((h.label, h.value.as_str()), ("Tokens added", "42K"));
        assert_eq!(h.note, "4% more input");
        assert!(h.line.contains("the last 24 hours"), "{}", h.line);
        // Graph context, notes and templates for typed requests: not one of them alone.
        assert!(h.line.starts_with("Argus added more than it removed in "), "{}", h.line);
        // More added than sent: nothing to compare with.
        assert_eq!(hero(&totals(10, -20), "24h").note, "");
    }

    #[test]
    fn the_cost_is_called_calculated_and_names_its_days() {
        let line = |share: Option<f64>, share_of_all: Option<f64>| {
            cost_line(&Proofs {
                window_days: 30,
                calculated: Some(Calculated {
                    removed_once: 9,
                    share,
                    share_of_all,
                    prompts_counted: true,
                    ..Default::default()
                }),
                ..Default::default()
            })
        };
        assert_eq!(
            line(Some(0.014), Some(0.0126)).unwrap(),
            "Tokens saved: about 1.3% of cost in the last 30 days, calculated"
        );
        assert_eq!(
            line(Some(-0.004), None).unwrap(),
            "Tokens added: about 0.4% more cost in the last 30 days, calculated"
        );
        assert_eq!(
            line(Some(-0.0001), None).unwrap(),
            "Tokens saved: about 0% of cost in the last 30 days, calculated"
        );
        // As long as one conversation misses templates the number is not the whole: the daemon says so.
        let note =
            "27 of 28 conversations do not count all templates for your requests yet, so the real saving is smaller.";
        let noted = |note: &str| {
            cost_line(&Proofs {
                window_days: 30,
                calculated: Some(Calculated {
                    removed_once: 9,
                    share_of_all: Some(0.049),
                    prompts_counted: true,
                    conversations: 28,
                    prompts_missing: 27,
                    prompts_note: Some(note.into()),
                    ..Default::default()
                }),
                ..Default::default()
            })
        };
        assert_eq!(
            noted(note).unwrap(),
            format!("Tokens saved: about 4.9% of cost in the last 30 days, calculated. {note}")
        );
        assert_eq!(
            noted("").unwrap(),
            "Tokens saved: about 4.9% of cost in the last 30 days, calculated"
        );
        // A daemon that has no such sentence.
        let older = Proofs {
            window_days: 30,
            calculated: Some(Calculated {
                removed_once: 9,
                share: Some(0.0194),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            cost_line(&older).unwrap(),
            "Tokens saved: about 1.9% of cost in the last 30 days, calculated without the templates for your requests"
        );
        // Nothing to say without a cost, without a token moved, and for an older daemon.
        assert_eq!(line(None, None), None);
        let idle = Proofs {
            window_days: 30,
            calculated: Some(Calculated {
                share: Some(0.),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(cost_line(&idle), None);
        assert_eq!(cost_line(&Proofs::default()), None);
    }

    #[test]
    fn an_empty_range_is_not_a_percentage() {
        let h = hero(&UsageBucket::default(), "30d");
        assert_eq!(h.value, "0");
        assert_eq!(h.line, "No Codex requests in the last 30 days");
    }

    #[test]
    fn shares_are_of_input_and_of_output() {
        let t = UsageBucket {
            requests: 1_204,
            input: 1_000_000,
            cached: 910_000,
            output: 10_000,
            reasoning: 4_000,
            ..Default::default()
        };
        let facts = numbers(&t, "30d");
        assert_eq!(
            facts.clone().map(|(_, value, _)| value),
            ["0", "91%", "1M", "10K", "1,204"]
        );
        assert_eq!(
            facts.clone().map(|(.., note)| note),
            [
                "0% less input",
                "910K tokens",
                "90K not cached",
                "40% thinking",
                "830 input each"
            ]
        );
        // In the narrowest window a number has about 18 letters of room for its note.
        assert!(
            facts
                .iter()
                .all(|(label, _, note)| label.len() <= 16 && note.len() <= 18)
        );
        // Nothing sent has no share, which is not the same as a share of 0.
        let nothing = numbers(&UsageBucket::default(), "30d");
        assert_eq!(nothing[1].1, widgets::UNKNOWN);
        assert!(nothing.iter().all(|(.., note)| note.is_empty()));
    }

    #[test]
    fn a_week_is_compared_in_words() {
        assert_eq!(change(0, 0), ("No activity".into(), false));
        assert_eq!(change(5, 0), ("New this week".into(), true));
        assert_eq!(change(100, 100), ("Same as last week".into(), false));
        assert_eq!(change(150, 100), ("+50%".into(), true));
        assert_eq!(change(0, 100), ("-100%".into(), false));
    }

    #[test]
    fn a_model_without_this_kind_of_tokens_keeps_its_row() {
        let model = |model: &str, input, reasoning| ModelUse {
            model: model.into(),
            input,
            reasoning,
            ..Default::default()
        };
        let models = [model("a", 10, 0), model("b", 30, 5), model("unused", 0, 0)];
        for (name, value) in MEASURES {
            assert_eq!(ranked(&models, value).len(), 2, "{name}");
        }
        assert_eq!(ranked(&models, |m| m.reasoning)[0].0.model, "b");
    }

    #[test]
    fn the_page_takes_all_of_the_width() {
        assert_eq!(widths(700., false), (700., 700.));
        assert_eq!(widths(980., true), (980., 482.));
        assert_eq!(widths(1704., true), (1704., 844.));
        assert_eq!(widths(2464., true), (2464., 1224.));
        // The names get what they need and leave most of the row to the bar.
        for (card, names) in [(482., 179.2), (692., 240.), (theme::PAGE_MIN, 240.)] {
            assert!((name_width(card) - names).abs() < 0.01, "{card}: {}", name_width(card));
        }
    }

    #[test]
    fn both_columns_end_at_the_same_height() {
        for week in [true, false] {
            for models in 0..=ROWS {
                for sessions in 0..=ROWS {
                    let right = right_height(true, models, sessions);
                    let rows = rows_to_level(right, week);
                    let projects = CARD + SENTENCE + ROW * rows as f32;
                    let left = if week {
                        height(&[CARD + SENTENCE + NUMBERS, projects])
                    } else {
                        projects
                    };
                    assert!(
                        (left - right).abs() <= ROW / 2. || rows == PROJECTS.1,
                        "{models} models, {sessions} sessions: {left} and {right}"
                    );
                }
            }
        }
        // One model, nothing running: the usual short page still lists a few projects.
        assert_eq!(rows_to_level(right_height(true, 1, 0), true), 5);
        assert_eq!(rows_to_level(right_height(false, 0, 0), false), PROJECTS.0);
    }

    #[test]
    fn projects_are_ranked_by_their_sessions() {
        let project = |name: &str, sessions, missing| Project {
            id: name.into(),
            name: name.into(),
            sessions,
            missing,
            ..Default::default()
        };
        let list = [
            project("few", 2, false),
            project("gone", 90, true),
            project("many", 40, false),
            project("none", 0, false),
        ];
        let names: Vec<SharedString> = project_rows(&list).into_iter().map(|row| row.name).collect();
        assert_eq!(names, ["many", "few"]);
    }

    #[test]
    fn a_session_says_its_state_in_words() {
        let mut session = LiveSession {
            project: Some("payments".into()),
            status: "running".into(),
            ..Default::default()
        };
        let row = session_row(&session);
        assert_eq!(
            (row.title.as_ref(), row.line.as_ref()),
            ("Untitled session", "payments · running")
        );
        session.project = None;
        assert_eq!(session_row(&session).line, "running");
    }
}

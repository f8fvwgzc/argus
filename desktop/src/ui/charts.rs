//! Drawings of token numbers: a bar split into shares, bars over a range, and the last year as a
//! map of days and as weeks. The last two are ported from Wake (`THIRD_PARTY_NOTICES.md`) and take
//! the width they get ([`WeekGrid`]); under each other their columns line up.
//!
//! The pointer is never between two days or bars: each takes its whole place, the gap included.

use gpui::{
    AnyElement, App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};

use super::projects::style::compact;
use super::widgets::{self, MONTHS};
use crate::api::projects::{UsageBucket, UsageSeries};
use crate::theme::{self, Palette};

/// Weeks in the year that is shown: as many as the daemon sends.
const WEEKS: usize = 53;
/// The part of its place a square of the map takes. The rest is the gap.
const FILL: f32 = 0.75;
/// How high a square and its gap become. In a wider window they grow in width alone, so that the
/// map fills its card and stays as low as the numbers around it.
const TALL: f32 = 22.;
const TALL_GAP: f32 = 7.;
/// The column of the weekdays.
pub const DAY_NAMES: f32 = 30.;
/// Room for the name of a month.
const MONTH_NAME: f32 = 22.;
/// Height of the bars of the weeks.
const BARS: f32 = 96.;
/// The widest bar of a range.
const BAR: f32 = 48.;
/// The lines of words under a picture: the names of the bars, and a legend.
const NAMES: f32 = 14.;
const LEGEND: f32 = 18.;
/// Between a picture and its words.
const GAP: f32 = 6.;
/// A square of a legend.
const KEY: f32 = 9.;
const RADIUS: Pixels = px(2.);
/// Strength of the four steps of the map.
const HEAT: [f32; 4] = [0.25, 0.5, 0.75, 1.];

/// The four parts of a token count, in the order and colours they are always shown in.
pub fn mix_parts(b: &UsageBucket) -> [(&'static str, i64); 4] {
    let (input, output) = (b.input.max(0), b.output.max(0));
    let cached = b.cached.clamp(0, input);
    let reasoning = b.reasoning.clamp(0, output);
    [
        ("Cached input", cached),
        ("Fresh input", input - cached),
        ("Output", output - reasoning),
        ("Thinking", reasoning),
    ]
}

/// One bar split by `parts`; a part that is there is at least 2 px wide.
pub fn mix_bar(parts: &[(&'static str, i64); 4], height: f32, p: &Palette) -> AnyElement {
    let total: i64 = parts.iter().map(|(_, n)| n).sum();
    let shown: Vec<(i64, Hsla)> = parts
        .iter()
        .zip(p.mix)
        .map(|((_, n), color)| (*n, color))
        .filter(|(n, _)| *n > 0)
        .collect();
    let (round, last, empty) = (px(height / 2.), shown.len().saturating_sub(1), p.muted);
    h_flex()
        .w_full()
        .h(px(height))
        .gap(px(2.))
        .when(total == 0, |s| s.rounded(round).bg(empty))
        .children(shown.into_iter().enumerate().map(|(i, (n, color))| {
            div()
                .h_full()
                .min_w(px(2.))
                .flex_basis(px(0.))
                // Above 1 in sum: when a part is held at its least width, the others still fill
                // the whole bar (a sum below 1 leaves a gap).
                .flex_grow(n as f32 / total as f32 * 1000.)
                .bg(color)
                .when(i == 0, |s| s.rounded_l(round))
                .when(i == last, |s| s.rounded_r(round))
        }))
        .into_any_element()
}

/// A square of a legend and its name.
pub fn key(color: Hsla, name: impl Into<SharedString>) -> Div {
    h_flex()
        .gap(px(5.))
        .child(div().size(px(KEY)).flex_none().rounded(RADIUS).bg(color))
        .child(name.into())
}

fn requests(n: i64) -> String {
    widgets::counted(n, "request")
}

/// What is under the pointer: a line and the parts of its tokens.
pub fn tip(
    b: &UsageBucket,
    head: impl Fn(&UsageBucket) -> String + 'static,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let b = b.clone();
    move |window, cx| {
        let head = head(&b);
        let parts: Vec<String> = mix_parts(&b)
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(name, n)| format!("{name} {}", compact(*n)))
            .collect();
        let text = if parts.is_empty() {
            head
        } else {
            format!("{head}\n{}", parts.join(" · "))
        };
        Tooltip::new(SharedString::from(text)).build(window, cx)
    }
}

// ------------------------------------------------------------------------------------------
// The chosen range
// ------------------------------------------------------------------------------------------

fn hour_name(hour: u32) -> String {
    match hour % 24 {
        0 => "12 AM".into(),
        12 => "12 PM".into(),
        h if h < 12 => format!("{h} AM"),
        h => format!("{} PM", h - 12),
    }
}

/// "2 PM" for an hour, "Dec 19" for a day.
pub fn slot_name(t: i64, hourly: bool) -> String {
    match widgets::local_time(t as f64) {
        Some(at) if hourly => hour_name(at.hour),
        Some(at) => format!("{} {}", MONTHS[at.month as usize - 1], at.day),
        None => t.to_string(),
    }
}

/// The slot with the most tokens.
pub fn peak(series: &UsageSeries) -> Option<usize> {
    let (ix, most) = series
        .buckets
        .iter()
        .map(|b| b.input + b.output)
        .enumerate()
        .max_by_key(|(_, n)| *n)?;
    (most > 0).then_some(ix)
}

/// One bar for each hour or day, the highest in full colour. As high as [`week_bars`] with its
/// legend, so that two cards with them end together.
pub fn bars(series: &UsageSeries, p: &Palette) -> AnyElement {
    const HEIGHT: f32 = BARS + GAP + LEGEND;
    let hourly = series.bucket == "hour";
    let count = series.buckets.len();
    let gap = px(if count > 12 { 4. } else { 8. });
    // Names under all bars when there is room, else under every sixth or seventh.
    let every = match count {
        0..=12 => 1,
        13..=24 => 6,
        _ => 7,
    };
    let top = peak(series);
    let max = top.map_or(1, |ix| series.buckets[ix].input + series.buckets[ix].output);
    let (accent, muted) = (p.accent, p.muted);
    let columns = series.buckets.iter().enumerate().map(|(ix, b)| {
        let total = b.input + b.output;
        let (height, color) = match total {
            0 => (2., muted),
            _ if Some(ix) == top => (HEIGHT, accent),
            _ => ((total as f32 / max as f32 * HEIGHT).max(3.6), accent.opacity(0.55)),
        };
        v_flex()
            .id(("overview-bar", ix))
            .flex_1()
            .min_w_0()
            .h_full()
            .pr(gap)
            .justify_end()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(BAR))
                    .h(px(height))
                    .flex_none()
                    .rounded(RADIUS)
                    .bg(color),
            )
            .tooltip(tip(b, move |b| {
                format!("{} · {}", requests(b.requests), slot_name(b.t, hourly))
            }))
    });
    v_flex()
        .gap(px(GAP))
        .child(h_flex().items_start().h(px(HEIGHT)).children(columns))
        .child(
            h_flex()
                .h(px(NAMES))
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .children(series.buckets.iter().enumerate().map(|(ix, b)| {
                    div()
                        .flex_1()
                        .w(px(0.))
                        .pr(gap)
                        .whitespace_nowrap()
                        .when(every == 1, |s| s.text_center())
                        .when(ix % every == 0, |s| s.child(slot_name(b.t, hourly)))
                })),
        )
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// The last year
// ------------------------------------------------------------------------------------------

/// The days of the last 53 weeks: the first is a Monday, the last is today. What is drawn from
/// them is counted once, when they arrive.
pub struct Year {
    days: Vec<UsageBucket>,
    weeks: Vec<UsageBucket>,
    /// The weeks in which a month begins, and its name.
    months: Vec<(usize, &'static str)>,
    /// What stands under the map.
    notes: SharedString,
}

/// The last seven days next to the seven before.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Week {
    pub requests: i64,
    pub tokens: i64,
    pub saved: i64,
    pub active_days: i64,
}

/// Days in a row with requests.
#[derive(Debug, Default, PartialEq, Eq)]
struct Streaks {
    current: usize,
    longest: usize,
    /// The busiest day: its place among the days.
    busiest: Option<usize>,
}

fn streaks(days: &[UsageBucket]) -> Streaks {
    let mut streaks = Streaks::default();
    let mut run = 0;
    for day in days {
        run = if day.requests > 0 { run + 1 } else { 0 };
        streaks.longest = streaks.longest.max(run);
    }
    // A day that has only begun does not end a streak.
    let ended = days.iter().rev().skip(1).take_while(|d| d.requests > 0).count();
    streaks.current = if run > 0 { run } else { ended };
    let busiest = days.iter().enumerate().max_by_key(|(_, d)| d.requests);
    streaks.busiest = busiest.filter(|(_, d)| d.requests > 0).map(|(ix, _)| ix);
    streaks
}

/// The streaks and the busiest day in words.
fn notes(days: &[UsageBucket]) -> String {
    let streaks = streaks(days);
    let mut notes = Vec::new();
    if streaks.current > 0 {
        notes.push(format!("{}-day streak", streaks.current));
    }
    if streaks.longest > 0 {
        notes.push(format!("Longest {}", widgets::counted(streaks.longest, "day")));
    }
    if let Some(day) = streaks.busiest.map(|ix| &days[ix]) {
        notes.push(format!(
            "Busiest {} ({})",
            slot_name(day.t, false),
            requests(day.requests)
        ));
    }
    notes.join(" · ")
}

/// The tokens of each week; the last one may have only begun.
fn weeks(days: &[UsageBucket]) -> Vec<UsageBucket> {
    days.chunks(7)
        .map(|days| {
            days.iter().fold(
                UsageBucket {
                    t: days[0].t,
                    ..Default::default()
                },
                |mut sum, d| {
                    sum.requests += d.requests;
                    sum.input += d.input;
                    sum.cached += d.cached;
                    sum.output += d.output;
                    sum.reasoning += d.reasoning;
                    sum.saved += d.saved;
                    sum
                },
            )
        })
        .collect()
}

/// The first week that starts in each month. The month the year begins in has no name.
fn months(weeks: &[UsageBucket]) -> Vec<(usize, &'static str)> {
    let mondays: Vec<Option<u32>> = weeks
        .iter()
        .map(|week| widgets::local_day(week.t).map(|(_, month, _)| month))
        .collect();
    mondays
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] != pair[1])
        .filter_map(|(ix, pair)| Some((ix + 1, MONTHS[pair[1]? as usize - 1])))
        .collect()
}

impl Year {
    /// From the `1y` series, whose last bucket is today.
    pub fn new(series: &UsageSeries) -> Option<Self> {
        let today = widgets::local_day_number(series.buckets.last()?.t)?;
        let first = today - widgets::days_since_monday(today) - (WEEKS as i64 - 1) * 7;
        let mut days = vec![UsageBucket::default(); usize::try_from(today - first + 1).ok()?];
        for bucket in &series.buckets {
            let ix = widgets::local_day_number(bucket.t).and_then(|day| usize::try_from(day - first).ok());
            if let Some(day) = ix.and_then(|ix| days.get_mut(ix)) {
                *day = bucket.clone();
            }
        }
        let weeks = weeks(&days);
        Some(Self {
            months: months(&weeks),
            notes: notes(&days).into(),
            weeks,
            days,
        })
    }

    pub fn has_activity(&self) -> bool {
        self.days.iter().any(|d| d.requests > 0)
    }

    /// The last seven days and the seven before them.
    pub fn last_weeks(&self) -> (Week, Week) {
        let sum = |days: &[UsageBucket]| Week {
            requests: days.iter().map(|d| d.requests).sum(),
            tokens: days.iter().map(|d| d.input + d.output).sum(),
            saved: days.iter().map(|d| d.saved).sum(),
            active_days: days.iter().filter(|d| d.requests > 0).count() as i64,
        };
        let (before, now) = self.days.split_at(self.days.len() - 7);
        (sum(now), sum(&before[before.len() - 7..]))
    }

    /// Share of this week's input that came from the cache.
    pub fn cached_this_week(&self) -> Option<String> {
        let week = self.weeks.last()?;
        (week.input > 0).then(|| widgets::pct(week.cached, week.input))
    }
}

/// Where the weeks stand in a picture of the year: week `n` begins at `left + n * step`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeekGrid {
    left: f32,
    /// A square, or the width of a bar: whole pixels, so that all are drawn equally large.
    cell: f32,
    /// From one week to the next.
    step: f32,
    /// Height of a square, and from one day to the next.
    tall: f32,
    down: f32,
}

impl WeekGrid {
    /// For a picture `width` px wide whose weeks begin after `left` px ([`DAY_NAMES`] for the map).
    /// The last week ends at the right edge, however wide the picture is.
    pub fn fit(width: f32, left: f32) -> Self {
        let room = (width - left).max(WEEKS as f32);
        let cell = (room / WEEKS as f32 * FILL).round().max(1.);
        let step = (room - cell) / (WEEKS - 1) as f32;
        let tall = cell.min(TALL);
        let down = tall + (step - cell).min(TALL_GAP);
        Self {
            left,
            cell,
            step,
            tall,
            down,
        }
    }

    /// The left edge of a week.
    fn x(&self, week: usize) -> f32 {
        self.left + self.step * week as f32
    }

    /// The right edge of the last week.
    fn end(&self) -> f32 {
        self.x(WEEKS - 1) + self.cell
    }

    /// Height of the map.
    fn height(&self) -> f32 {
        self.down * 6. + self.tall
    }

    fn radius(&self) -> Pixels {
        px((self.tall / 5.).round()).max(RADIUS)
    }
}

/// The names of the months over or under their weeks. One that would reach over the edge is left
/// out.
fn month_names(year: &Year, grid: WeekGrid, p: &Palette) -> Div {
    div()
        .relative()
        .w_full()
        .flex_none()
        .h(px(NAMES))
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .children(
            year.months
                .iter()
                .filter(|(week, _)| grid.x(*week) + MONTH_NAME <= grid.end())
                .map(|(week, name)| div().absolute().top_0().left(px(grid.x(*week))).child(*name)),
        )
}

/// A square for each day of the year, stronger with more requests.
pub fn day_map(year: &Year, grid: WeekGrid, p: &Palette) -> AnyElement {
    /// Height of a weekday's name.
    const NAME: f32 = 13.;
    let most = year.days.iter().map(|d| d.requests).max().unwrap_or(0).max(1);
    let (accent, muted, radius) = (p.accent, p.muted, grid.radius());
    let heat = |n: i64| match n {
        0 => muted,
        n => accent.opacity(HEAT[((n as f32 / most as f32 * 4.).ceil() as usize).clamp(1, 4) - 1]),
    };
    let names = div()
        .relative()
        .flex_none()
        .w(px(grid.left))
        .h_full()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .children([(0., "Mon"), (2., "Wed"), (4., "Fri")].map(|(row, name)| {
            div()
                .absolute()
                .left_0()
                // In the middle of its row of squares.
                .top(px(grid.down * row + (grid.tall - NAME) / 2.))
                .line_height(px(NAME))
                .child(name)
        }));
    let weeks = year.days.chunks(7).enumerate().map(|(week, days)| {
        v_flex().flex_none().children(days.iter().enumerate().map(|(row, day)| {
            let (n, t) = (day.requests, day.t);
            div()
                .id(("overview-day", week * 7 + row))
                .flex_none()
                .w(px(grid.step))
                .h(px(grid.down))
                .child(div().w(px(grid.cell)).h(px(grid.tall)).rounded(radius).bg(heat(n)))
                .tooltip(move |window, cx| {
                    Tooltip::new(SharedString::from(format!("{} · {}", requests(n), day_name(t)))).build(window, cx)
                })
        }))
    });
    let square = |color: Hsla| div().size(px(KEY)).flex_none().rounded(RADIUS).bg(color);
    let legend = h_flex()
        .flex_none()
        .gap(px(3.))
        .child("Less")
        .child(square(muted))
        .children(HEAT.map(|step| square(accent.opacity(step))))
        .child("More");
    v_flex()
        .gap(px(GAP))
        .child(month_names(year, grid, p))
        .child(
            h_flex()
                .items_start()
                .flex_none()
                .h(px(grid.height()))
                .child(names)
                .children(weeks),
        )
        .child(
            h_flex()
                .pt(theme::XS)
                .gap(theme::MD)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(div().flex_1().min_w_0().truncate().child(year.notes.clone()))
                .child(legend),
        )
        .into_any_element()
}

fn day_name(t: i64) -> String {
    match widgets::local_day(t) {
        Some((year, month, day)) => format!("{} {day}, {year}", MONTHS[month as usize - 1]),
        None => widgets::UNKNOWN.into(),
    }
}

/// A bar for each week of the year, split into the four kinds of tokens.
pub fn week_bars(year: &Year, grid: WeekGrid, p: &Palette) -> AnyElement {
    let total = |b: &UsageBucket| b.input + b.output;
    let max = year.weeks.iter().map(total).max().unwrap_or(0).max(1);
    let (mix, muted) = (p.mix, p.muted);
    let columns = year.weeks.iter().enumerate().map(|(ix, week)| {
        let sum = total(week);
        let height = if sum == 0 {
            2.
        } else {
            (sum as f32 / max as f32 * BARS).max(3.)
        };
        // The first kind is at the bottom.
        let parts: Vec<(i64, Hsla)> = mix_parts(week)
            .into_iter()
            .zip(mix)
            .rev()
            .filter(|((_, n), _)| *n > 0)
            .map(|((_, n), color)| (n, color))
            .collect();
        let last = parts.len().saturating_sub(1);
        v_flex()
            .id(("overview-week", ix))
            .flex_none()
            .w(px(grid.step))
            .h_full()
            .justify_end()
            .child(
                v_flex()
                    .flex_none()
                    .w(px(grid.cell))
                    .h(px(height))
                    .when(parts.is_empty(), |s| s.rounded(RADIUS).bg(muted))
                    .children(parts.into_iter().enumerate().map(|(i, (n, color))| {
                        div()
                            .w_full()
                            .flex_none()
                            .h(px(n as f32 / sum as f32 * height))
                            .bg(color)
                            .when(i == 0, |s| s.rounded_t(RADIUS))
                            .when(i == last, |s| s.rounded_b(RADIUS))
                    })),
            )
            .tooltip(tip(week, |week| {
                format!("Week of {} · {}", slot_name(week.t, false), requests(week.requests))
            }))
    });
    v_flex()
        .gap(px(GAP))
        .child(
            h_flex()
                .items_start()
                .flex_none()
                .h(px(BARS))
                .child(div().flex_none().w(px(grid.left)))
                .children(columns),
        )
        .child(month_names(year, grid, p))
        .child(
            h_flex()
                .h(px(LEGEND))
                .gap(theme::MD)
                .pl(px(grid.left))
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .children(
                    mix_parts(&UsageBucket::default())
                        .into_iter()
                        .zip(mix)
                        .map(|((name, _), color)| key(color, name)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    fn tokens(input: i64, cached: i64, output: i64, reasoning: i64) -> UsageBucket {
        UsageBucket {
            input,
            cached,
            output,
            reasoning,
            ..Default::default()
        }
    }

    /// Noon of the days up to Saturday, 19 December 2026, with these requests.
    fn year_of(requests: &[i64]) -> Year {
        let last = 1_797_681_600;
        let count = requests.len() as i64;
        Year::new(&UsageSeries {
            bucket: "day".into(),
            buckets: requests
                .iter()
                .zip(0..)
                .map(|(n, ix)| UsageBucket {
                    t: last - (count - 1 - ix) * DAY,
                    requests: *n,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn the_parts_add_up_to_input_and_output() {
        assert_eq!(mix_parts(&tokens(100, 80, 10, 4)).map(|(_, n)| n), [80, 20, 6, 4]);
        // A provider that counts more cached than input tokens must not make a negative part.
        assert_eq!(mix_parts(&tokens(10, 90, 5, 9)).map(|(_, n)| n), [10, 0, 0, 5]);
        assert_eq!(mix_parts(&UsageBucket::default()).map(|(_, n)| n), [0; 4]);
    }

    #[test]
    fn names_are_hours_or_days() {
        assert_eq!([0, 9, 12, 23].map(hour_name), ["12 AM", "9 AM", "12 PM", "11 PM"]);
        assert!(slot_name(1_797_487_200, false).starts_with("Dec "));
    }

    #[test]
    fn a_year_starts_on_a_monday_and_ends_today() {
        let year = year_of(&[1; 371]);
        assert_eq!(year.days.len(), 52 * 7 + 6, "Saturday is the sixth day of its week");
        assert!(year.days.iter().all(|d| d.requests == 1), "no day is missing");
        assert_eq!(year.weeks.len(), WEEKS);
        assert_eq!(year.weeks[52].requests, 6);
        // A shorter answer fills the end of the year and leaves the rest empty.
        let short = year_of(&[2, 3]);
        assert_eq!(short.days.len(), 370);
        assert_eq!(short.days.iter().map(|d| d.requests).sum::<i64>(), 5);
        assert!(Year::new(&UsageSeries::default()).is_none());
    }

    #[test]
    fn this_week_is_compared_with_the_one_before() {
        let mut requests = [0; 14];
        requests[..7].copy_from_slice(&[1, 0, 1, 0, 0, 0, 0]);
        requests[7..].copy_from_slice(&[0, 5, 5, 0, 0, 5, 5]);
        let (now, before) = year_of(&requests).last_weeks();
        assert_eq!((now.requests, now.active_days), (20, 4));
        assert_eq!((before.requests, before.active_days), (2, 2));
    }

    #[test]
    fn a_streak_survives_the_morning_of_a_new_day() {
        let streaks = |requests: &[i64]| streaks(&year_of(requests).days);
        assert_eq!(
            streaks(&[1, 1, 9, 0, 1, 1]),
            Streaks {
                current: 2,
                longest: 3,
                busiest: Some(366)
            }
        );
        assert_eq!(streaks(&[1, 1, 0]).current, 2, "nothing sent yet today is not the end");
        assert_eq!(streaks(&[1, 1, 0, 0]).current, 0);
        assert_eq!(streaks(&[0, 0]), Streaks::default());
        assert_eq!(
            year_of(&[1, 1, 9, 0, 1, 1]).notes,
            "2-day streak · Longest 3 days · Busiest Dec 16 (9 requests)"
        );
        assert_eq!(year_of(&[0, 0]).notes, "");
    }

    /// Widths of a card's picture: the narrowest window, half and whole pages, full screen with and
    /// without the sidebar, a large display.
    const WIDTHS: [f32; 9] = [448., 634., 658., 666., 874., 946., 1366., 1670., 2430.];

    #[test]
    fn the_weeks_take_the_width_there_is() {
        for width in WIDTHS {
            for left in [0., DAY_NAMES] {
                let grid = WeekGrid::fit(width, left);
                assert!((grid.end() - width).abs() < 0.1, "{width}: {grid:?}");
                assert_eq!(grid.cell.fract(), 0., "whole pixels");
            }
        }
        // The squares grow with the page. Beyond their largest height they grow in width alone.
        let cells = [634., 946., 1366., 2430.].map(|width| {
            let grid = WeekGrid::fit(width, DAY_NAMES);
            (grid.cell, grid.tall)
        });
        assert_eq!(cells, [(9., 9.), (13., 13.), (19., 19.), (34., TALL)]);
        let highest = WeekGrid::fit(4000., 0.).height();
        assert_eq!(highest, (TALL + TALL_GAP) * 6. + TALL);
        // No width breaks them.
        assert!(WeekGrid::fit(0., DAY_NAMES).cell >= 1.);
    }

    /// The day and the bar the pointer is on are found by the places they take: these must be next
    /// to each other, and each must hold what is drawn for it.
    #[test]
    fn the_pointer_finds_the_day_it_is_on() {
        for (width, left) in WIDTHS.into_iter().flat_map(|width| [(width, 0.), (width, DAY_NAMES)]) {
            let grid = WeekGrid::fit(width, left);
            assert_eq!(grid.x(0), left, "the first place begins after the names");
            for week in 0..WEEKS {
                let (from, to) = (grid.x(week), grid.x(week + 1));
                assert!((to - from - grid.step).abs() < 0.01, "no hole between two places");
                assert!(from + grid.cell < to, "a square is in its place, with a gap after it");
            }
            // The last places reach over the edge by one gap, which the margin of a card holds.
            assert!(grid.x(WEEKS) - width < f32::from(theme::LG));
            assert!(grid.down * 7. - grid.height() < f32::from(theme::LG) / 2.);
        }
    }

    #[test]
    fn months_are_named_at_their_first_week() {
        let year = year_of(&[1; 371]);
        assert_eq!(year.months.len(), 12);
        for (week, name) in &year.months {
            let (_, month, day) = widgets::local_day(year.weeks[*week].t).unwrap();
            assert_eq!(MONTHS[month as usize - 1], *name);
            assert!(day <= 7, "{name} begins in the week before");
        }
    }
}

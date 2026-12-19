//! The chat transcript (DESIGN.md section 2, "Live and session transcripts"): one centred column
//! that reads like a conversation. Codex sessions, the runs of an issue and the Reviewer all use
//! it.
//!
//! - The user's text is a soft bubble on the right; the agent's text is plain markdown.
//! - Work between two messages folds into one quiet card ("Ran 3 commands, edited state.rs");
//!   a click opens its steps, and a step opens its output. A single step opens its output at once.
//! - The owner turns its data into [`Block`]s and hands over the whole list each time;
//!   [`ChatView::set_blocks`] finds what changed, so scroll position, opened steps and parsed
//!   markdown stay. Rows are measured lazily (a gpui `list`); only visible ones are drawn.
//! - The view follows the newest block until the user scrolls up; "Jump to latest" resumes it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId, Entity, FollowMode,
    ImageSource, InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Pixels, Render,
    Resource, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, list, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use super::{icons, parts};
use crate::theme::{self, Palette};
use crate::ui::projects::style;
use crate::ui::widgets::{Tone, wide_tip};

/// Characters and lines of a user message shown before "Show more".
const BUBBLE_CHARS: usize = 700;
const BUBBLE_LINES: usize = 8;
/// Widest bubble.
const BUBBLE_WIDTH: Pixels = px(540.);
/// Tallest output of an opened step.
const OUTPUT_HEIGHT: f32 = 320.;

/// What a step did; picks its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Command,
    Edit,
    Read,
    Search,
    Tool,
    Web,
    Memory,
    Thought,
    Plan,
}

impl StepKind {
    /// The first word of a card with one step.
    fn verb(self) -> &'static str {
        match self {
            Self::Command => "Ran",
            Self::Edit => "Edited",
            Self::Read => "Read",
            Self::Search => "Searched",
            Self::Tool => "Called",
            Self::Web => "Web search",
            Self::Memory => "Used its memory",
            Self::Thought => "Thinking",
            Self::Plan => "Plan",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Command => icons::terminal(),
            Self::Edit => icons::file_diff(),
            Self::Read => icons::file(),
            Self::Search => icons::search(),
            Self::Tool => icons::graph(),
            Self::Web => Icon::new(IconName::Globe),
            Self::Memory | Self::Thought => icons::brain(),
            Self::Plan => icons::list_checks(),
        }
    }
}

/// One step of the work between two messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: u64,
    pub kind: StepKind,
    /// The command, the file, the tool and its argument.
    pub title: SharedString,
    /// Right side: exit code, duration.
    pub note: SharedString,
    /// Shown when the step is opened.
    pub detail: Option<SharedString>,
    pub failed: bool,
    /// Still going since this time (milliseconds).
    pub running_since: Option<i64>,
}

/// A row of the transcript. Ids are stable across updates and unique within a kind of block.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    User {
        id: u64,
        text: SharedString,
    },
    Text {
        id: u64,
        text: SharedString,
    },
    Steps {
        id: u64,
        summary: SharedString,
        steps: Vec<Step>,
    },
    Note {
        id: u64,
        text: SharedString,
        tone: Tone,
    },
    /// Which model did the work that follows, in one quiet line.
    Run {
        id: u64,
        text: SharedString,
    },
    /// Drawn by the owner ([`ChatView::set_custom`]); `version` changes when it looks different.
    Custom {
        id: u64,
        version: u64,
    },
}

type CustomRow = Rc<dyn Fn(u64, &mut Window, &mut App) -> AnyElement>;

/// The transcript list.
pub struct ChatView {
    blocks: Vec<Block>,
    list: ListState,
    /// Parsed markdown per text block.
    texts: HashMap<u64, (SharedString, Entity<TextViewState>)>,
    open_groups: HashSet<u64>,
    open_steps: HashSet<u64>,
    whole_bubbles: HashSet<u64>,
    custom: Option<CustomRow>,
}

impl ChatView {
    /// An empty transcript that follows its end.
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            blocks: Vec::new(),
            list,
            texts: HashMap::new(),
            open_groups: HashSet::new(),
            open_steps: HashSet::new(),
            whole_bubbles: HashSet::new(),
            custom: None,
        }
    }

    /// Sets what draws [`Block::Custom`] rows.
    pub fn set_custom(&mut self, row: impl Fn(u64, &mut Window, &mut App) -> AnyElement + 'static) {
        self.custom = Some(Rc::new(row));
    }

    /// Forgets everything: another conversation is shown.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.blocks.clear();
        self.texts.clear();
        self.open_groups.clear();
        self.open_steps.clear();
        self.whole_bubbles.clear();
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// True when there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Follows the newest block again (after the user sent something).
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// Replaces the transcript; only rows that differ are measured and drawn again.
    pub fn set_blocks(&mut self, blocks: Vec<Block>, cx: &mut Context<Self>) {
        let Some((old, new)) = changed(&self.blocks, &blocks) else {
            return;
        };
        for block in &blocks[new.clone()] {
            let Block::Text { id, text } = block else { continue };
            match self.texts.get_mut(id) {
                Some((shown, _)) if shown == text => {}
                Some((shown, state)) => {
                    *shown = text.clone();
                    state.update(cx, |state, cx| state.set_text(text, cx));
                }
                None => {
                    let state = cx.new(|cx| TextViewState::markdown(text, cx));
                    self.texts.insert(*id, (text.clone(), state));
                }
            }
        }
        self.list.splice(old, new.len());
        self.blocks = blocks;
        cx.notify();
    }

    fn toggle(&mut self, ix: usize, set: fn(&mut Self) -> &mut HashSet<u64>, id: u64, cx: &mut Context<Self>) {
        let set = set(self);
        if !set.remove(&id) {
            set.insert(id);
        }
        // Opening a row grows it: keep the view where it is instead of snapping to the end.
        self.list.pause_following_tail();
        self.list.remeasure_items(ix..ix + 1);
        cx.notify();
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(block) = self.blocks.get(ix).cloned() else {
            return div().into_any_element();
        };
        let p = theme::palette(cx);
        let inner = match block {
            Block::User { id, text } => self.bubble(ix, id, text, &p, cx),
            Block::Text { id, .. } => match self.texts.get(&id) {
                Some((_, state)) => words(state).into_any_element(),
                None => div().into_any_element(),
            },
            Block::Steps { id, summary, steps } => self.steps(ix, id, summary, &steps, &p, cx),
            Block::Note { text, tone, .. } => note(text, tone, &p),
            Block::Run { id, text } => run(id, text, &p),
            Block::Custom { id, .. } => match self.custom.clone() {
                Some(row) => row(id, window, cx),
                None => div().into_any_element(),
            },
        };
        let last = ix + 1 == self.blocks.len();
        column(
            div()
                .pt(if ix == 0 { theme::LG } else { theme::SM })
                .pb(if last { theme::XXL } else { theme::SM })
                .child(inner),
        )
        .into_any_element()
    }

    fn bubble(&self, ix: usize, id: u64, text: SharedString, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let short = shortened(&text);
        let whole = self.whole_bubbles.contains(&id);
        let shown = match &short {
            Some(short) if !whole => short.clone(),
            _ => text,
        };
        h_flex()
            .w_full()
            .justify_end()
            .child(
                v_flex()
                    .min_w_0()
                    .max_w(BUBBLE_WIDTH)
                    .px(px(14.))
                    .py(theme::SM)
                    .gap(theme::XS)
                    .rounded(theme::RADIUS_CARD)
                    .bg(p.muted)
                    .text_size(theme::MESSAGE_USER)
                    .line_height(relative(1.85))
                    .child(div().child(shown))
                    .when(short.is_some(), |s| {
                        s.child(
                            div()
                                .id(("bubble-more", id))
                                .cursor_pointer()
                                .text_size(theme::LABEL)
                                .text_color(p.dim)
                                .child(if whole { "Show less" } else { "Show more" })
                                .on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle(ix, |s| &mut s.whole_bubbles, id, cx)
                                    }),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn steps(
        &self,
        ix: usize,
        id: u64,
        summary: SharedString,
        steps: &[Step],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open_groups.contains(&id);
        let running = steps.iter().rev().find(|s| s.running_since.is_some());
        let failed = steps.iter().filter(|s| s.failed).count();
        let (label, rest): (SharedString, SharedString) = match (running, steps) {
            (Some(step), _) => (running_line(step, crate::ui::widgets::unix_now_ms()).into(), "".into()),
            (None, [one]) => (one.kind.verb().into(), one_line(&one.title).into()),
            _ => (summary, "".into()),
        };
        let right = match (running, steps) {
            (Some(_), _) => Some(busy_dots(("steps-busy", id), p)),
            (None, [one]) if !one.note.is_empty() => Some(step_note(one.note.clone(), one.failed, p)),
            (None, _) if failed > 0 => Some(step_note(format!("{failed} failed").into(), true, p)),
            _ => None,
        };
        let head = parts::fold_head(("steps", id), label, rest, open, p)
            .children(right)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, |s| &mut s.open_groups, id, cx)));
        let mut card = parts::fold_card(p).child(head);
        if open {
            card = card.child(match steps {
                [one] => {
                    let text = match &one.detail {
                        Some(detail) if one.kind == StepKind::Command => format!("$ {}\n\n{detail}", one.title).into(),
                        Some(detail) => detail.clone(),
                        None => one.title.clone(),
                    };
                    div()
                        .px(theme::MD)
                        .pb(theme::MD)
                        .child(code_box(("step-detail", one.id), text, theme::mono(cx), p))
                }
                many => v_flex()
                    .px(theme::ICON_GAP)
                    .pb(theme::ICON_GAP)
                    .children(many.iter().map(|step| self.step(ix, step, p, cx))),
            });
        }
        card.into_any_element()
    }

    fn step(&self, ix: usize, step: &Step, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = step.id;
        let open = self.open_steps.contains(&id);
        let has_detail = step.detail.is_some();
        let hover = p.hover;
        let note = match step.running_since {
            Some(since) => style::duration(crate::ui::widgets::unix_now_ms() - since).into(),
            None => step.note.clone(),
        };
        let mono = theme::mono(cx);
        let row = h_flex()
            .id(("step", id))
            .h(px(28.))
            .gap(theme::SM)
            .px(theme::ICON_GAP)
            .rounded(theme::RADIUS_BUTTON)
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .when(has_detail, |s| {
                s.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, |s| &mut s.open_steps, id, cx)))
            })
            .child(
                step.kind
                    .icon()
                    .size(px(13.))
                    .flex_none()
                    .text_color(if step.failed { p.bad } else { p.dim }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(matches!(step.kind, StepKind::Command | StepKind::Read), |s| {
                        s.font_family(mono.clone()).text_size(theme::LABEL)
                    })
                    .child(one_line(&step.title)),
            )
            .child(step_note(note, step.failed, p));
        let detail = step.detail.clone().filter(|_| open).map(|text| {
            code_box(("step-detail", id), text, mono, p)
                .mx(theme::ICON_GAP)
                .mb(theme::ICON_GAP)
                .into_any_element()
        });
        v_flex().w_full().child(row).children(detail).into_any_element()
    }
}

/// Right side of a step: its exit code and how long it took.
fn step_note(text: SharedString, failed: bool, p: &Palette) -> AnyElement {
    div()
        .flex_none()
        .text_size(theme::LABEL)
        .text_color(if failed { p.bad } else { p.dim })
        .font_features(theme::tabular())
        .child(text)
        .into_any_element()
}

/// A quiet pill in the middle for what happened to the conversation, a box for an error.
fn note(text: SharedString, tone: Tone, p: &Palette) -> AnyElement {
    if tone == Tone::Dim {
        return h_flex()
            .w_full()
            .justify_center()
            .child(
                div()
                    .px(px(10.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(p.muted)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(text),
            )
            .into_any_element();
    }
    let color = tone.color(p);
    div()
        .w_full()
        .px(theme::MD)
        .py(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(gpui::Hsla { a: 0.35, ..color })
        .text_size(theme::CAPTION)
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// One line that never wraps: the tooltip has all of it.
fn run(id: u64, text: SharedString, p: &Palette) -> AnyElement {
    div()
        .id(("run", id))
        .w_full()
        .truncate()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .font_features(theme::tabular())
        .child(text.clone())
        .tooltip(wide_tip(text))
        .into_any_element()
}

impl Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix: usize, window, cx| this.row(ix, window, cx)),
        )
        .size_full();
        // Not at the end and not following: offer the way back.
        let behind = !self.list.is_following_tail() && self.list.is_scrolled_to_end() == Some(false);
        div()
            .id("chat")
            .relative()
            .size_full()
            .child(rows)
            .vertical_scrollbar(&self.list)
            .when(behind, |s| {
                s.child(
                    h_flex()
                        .absolute()
                        .bottom(px(10.))
                        .left_0()
                        .w_full()
                        .justify_center()
                        .child(
                            h_flex()
                                .id("chat-latest")
                                .gap(px(6.))
                                .h(px(28.))
                                .px(theme::MD)
                                .rounded_full()
                                .shadow_sm()
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.line_strong)
                                .cursor_pointer()
                                .text_size(theme::LABEL)
                                .text_color(p.dim)
                                .child("Jump to latest")
                                .child(Icon::new(IconName::ArrowDown).size(px(12.)))
                                .on_click(cx.listener(|this, _, _, cx| this.follow(cx))),
                        ),
                )
            })
    }
}

/// The centred reading column every row sits in.
pub fn column(row: impl IntoElement) -> gpui::Div {
    h_flex()
        .w_full()
        .px(parts::PAGE_INSET)
        .justify_center()
        .child(div().w_full().min_w_0().max_w(theme::READING_WIDTH).child(row))
}

/// The agent's words in a conversation.
pub fn words(state: &Entity<TextViewState>) -> gpui::Div {
    div()
        .w_full()
        .text_size(theme::MESSAGE)
        .line_height(relative(1.9))
        .child(markdown(state))
}

/// Markdown of an agent. Images are never loaded: the text can come from a repository or a pull
/// request, and fetching a picture would tell its server that (and what) was read here.
pub fn markdown(state: &Entity<TextViewState>) -> TextView {
    TextView::new(state)
        .selectable(true)
        .image_source(|_| ImageSource::Resource(Resource::Embedded("".into())))
}

/// Output or code in a hairline box that scrolls on its own.
pub fn code_box(
    id: impl Into<ElementId>,
    text: SharedString,
    mono: SharedString,
    p: &Palette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .max_h(px(OUTPUT_HEIGHT))
        .overflow_y_scroll()
        .px(theme::MD)
        .py(px(10.))
        .rounded(theme::RADIUS_ROW)
        .bg(p.muted)
        .font_family(mono)
        .text_size(theme::MONO)
        .line_height(relative(1.55))
        .text_color(p.dim)
        .child(text)
}

/// Three dots that light up one after another while something runs.
pub fn busy_dots(id: impl Into<ElementId>, p: &Palette) -> AnyElement {
    let accent = p.accent;
    let dot = move |opacity: f32| div().size(px(4.)).rounded_full().bg(accent).opacity(opacity);
    h_flex()
        .flex_none()
        .gap(px(3.))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1200)).repeat(),
            move |row, t| {
                row.children((0..3).map(|i| {
                    let phase = (t - i as f32 * 0.18).rem_euclid(1.0);
                    dot(if phase < 0.4 { 1.0 } else { 0.3 })
                }))
            },
        )
        .into_any_element()
}

/// "Running cargo test · 1 min 12 s".
fn running_line(step: &Step, now: i64) -> String {
    let verb = match step.kind {
        StepKind::Command => "Running",
        StepKind::Edit => "Editing",
        StepKind::Read => "Reading",
        StepKind::Search | StepKind::Web => "Searching",
        StepKind::Tool => "Calling",
        StepKind::Memory => return "Using its memory".into(),
        StepKind::Thought => return "Thinking".into(),
        StepKind::Plan => return "Planning".into(),
    };
    let since = step.running_since.unwrap_or(now);
    format!("{verb} {} · {}", step.title, style::duration(now - since))
}

/// A title that fits a row: a command of several lines shows its first one.
fn one_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first.to_string()
    }
}

/// The first lines of a long message, or `None` when it is short enough to show whole.
fn shortened(text: &str) -> Option<SharedString> {
    let by_lines = text.match_indices('\n').nth(BUBBLE_LINES - 1).map(|(at, _)| at);
    let by_chars = text.char_indices().nth(BUBBLE_CHARS).map(|(at, _)| at);
    let end = match (by_lines, by_chars) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    Some(format!("{}…", text[..end].trim_end()).into())
}

/// The ranges of `old` and `new` that differ, or `None` when the two are equal.
fn changed(old: &[Block], new: &[Block]) -> Option<(Range<usize>, Range<usize>)> {
    if old == new {
        return None;
    }
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let same_end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    Some((start..old.len() - same_end, start..new.len() - same_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: u64, text: &str) -> Block {
        Block::Text {
            id,
            text: text.to_string().into(),
        }
    }

    #[test]
    fn only_the_rows_that_differ_are_replaced() {
        let old = vec![text(1, "a"), text(2, "b"), text(3, "c")];
        assert_eq!(changed(&old, &old), None);
        let mut grown = old.clone();
        grown.push(text(4, "d"));
        assert_eq!(changed(&old, &grown), Some((3..3, 3..4)));
        let mut edited = old.clone();
        edited[1] = text(2, "b2");
        assert_eq!(changed(&old, &edited), Some((1..2, 1..2)));
        assert_eq!(changed(&old, &[]), Some((0..3, 0..0)));
        // The same row twice: prefix and suffix never overlap.
        let twice = vec![text(1, "a"), text(1, "a")];
        assert_eq!(changed(&twice, &twice[..1]), Some((1..2, 1..1)));
    }

    #[test]
    fn long_messages_are_shortened_at_a_character_boundary() {
        assert_eq!(shortened("short"), None);
        let lines = ["line"; 12].join("\n");
        assert_eq!(shortened(&lines).unwrap().lines().count(), BUBBLE_LINES);
        let umlauts = "ü".repeat(BUBBLE_CHARS + 5);
        assert_eq!(shortened(&umlauts).unwrap().chars().count(), BUBBLE_CHARS + 1);
    }

    #[test]
    fn a_command_of_several_lines_shows_its_first() {
        assert_eq!(one_line("cargo test"), "cargo test");
        assert_eq!(one_line("\n  cat <<E\nx\nE\n"), "cat <<E …");
        assert_eq!(one_line(""), "");
    }

    #[test]
    fn the_running_step_is_named_with_its_time() {
        let step = Step {
            id: 1,
            kind: StepKind::Command,
            title: "cargo test".into(),
            note: "".into(),
            detail: None,
            failed: false,
            running_since: Some(1_000),
        };
        assert_eq!(running_line(&step, 43_000), "Running cargo test · 42 s");
    }
}

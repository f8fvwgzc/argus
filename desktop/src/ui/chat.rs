//! The chat transcript (DESIGN.md section 2, "Live and session transcripts"): one centred column
//! that reads like a conversation. Codex sessions, the runs of an issue and the Reviewer all use
//! it.
//!
//! - The user's text is a soft bubble on the right; the agent's text is plain markdown.
//! - What somebody else said (a teammate, a teammate's agent) is an outlined bubble on the left
//!   under a line with the name, as it was written: no markdown and no links, because the words
//!   come from another computer ([`Block::Said`]). What the team said since the last turn of an
//!   issue is one folded line ([`Block::Team`]).
//! - Work between two messages folds into one quiet card ("Ran 3 commands, edited state.rs");
//!   a click opens its steps, and a step opens its output. A single step opens its output at once.
//! - The owner turns its data into [`Block`]s and hands over the whole list each time;
//!   [`ChatView::set_blocks`] finds what changed, so scroll position, opened steps and parsed
//!   markdown stay. Rows are measured lazily (a gpui `list`); only visible ones are drawn.
//! - The view follows the newest block until the user scrolls up; "Jump to latest" resumes it.
//!   What is read then stays where it is, whatever comes in, grows or goes away around it.

use std::collections::{HashMap, HashSet};
use std::mem::{Discriminant, discriminant};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId, Entity, FollowMode, FontWeight,
    ImageSource, InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ObjectFit,
    ParentElement as _, Pixels, Render, Resource, SharedString, StatefulInteractiveElement as _, StyleRefinement,
    Styled, StyledImage as _, Window, div, img, list, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::{TextView, TextViewState, TextViewStyle};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use super::{icons, parts};
use crate::app::app_state;
use crate::cli::home_dir;
use crate::theme::{self, Palette};
use crate::ui::projects::fixtures::percent_decode;
use crate::ui::projects::style;
use crate::ui::widgets::{Tone, wide_tip};

/// Characters and lines of a user message shown before "Show more".
const BUBBLE_CHARS: usize = 700;
const BUBBLE_LINES: usize = 8;
/// Widest bubble.
const BUBBLE_WIDTH: Pixels = px(540.);
/// Side of a picture that was sent.
const SENT_PICTURE: Pixels = px(96.);
/// Tallest output of an opened step.
const OUTPUT_HEIGHT: f32 = 320.;
/// Characters of an address in the tooltip of its link.
const ADDRESS_CHARS: usize = 300;
/// Rows of each side that are compared where two transcripts differ: it has to stay quick.
const COMPARED: usize = 2_000;
/// Characters at the beginning of an answer that make it the same one after a restart.
const KNOWN_BY: usize = 80;
/// How far the words of a numbered task stand from the left edge of the list.
const TASK_INDENT: Pixels = px(18.);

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

/// The notes of a step that the user ended, or never let begin: it did not fail.
pub const STOPPED: &str = "stopped";
pub const REFUSED: &str = "refused";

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
    /// Files of the pictures the user sent with the next bubble.
    Pictures {
        id: u64,
        files: Vec<SharedString>,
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
    /// What somebody else said: a teammate, or a teammate's agent. Drawn as written.
    Said {
        id: u64,
        /// The line over the words ("Bat", "Bat's Codex"); empty when the row before is by the
        /// same speaker.
        who: SharedString,
        /// The speaker is an agent: the line has its mark.
        agent: bool,
        /// The time, as the line shows it.
        when: SharedString,
        text: SharedString,
    },
    /// What the team said and did since the last turn, as the agent got it: one folded line
    /// that opens to the text.
    Team {
        id: u64,
        /// Posts and facts in it; 0 when the engine did not count them.
        count: usize,
        text: SharedString,
    },
}

impl Block {
    /// What makes it the same row while its text grows.
    fn key(&self) -> Key<'_> {
        let id = match self {
            Self::User { id, .. }
            | Self::Pictures { id, .. }
            | Self::Text { id, .. }
            | Self::Steps { id, .. }
            | Self::Note { id, .. }
            | Self::Run { id, .. }
            | Self::Custom { id, .. }
            | Self::Said { id, .. }
            | Self::Team { id, .. } => *id,
        };
        (discriminant(self), id, "")
    }

    /// The same for rows that were numbered anew: what they say, as far as it stays while they grow.
    fn said(&self) -> Key<'_> {
        let words: &str = match self {
            Self::User { text, .. }
            | Self::Note { text, .. }
            | Self::Run { text, .. }
            | Self::Said { text, .. }
            | Self::Team { text, .. } => text,
            Self::Pictures { files, .. } => files.first().map_or("", |file| file),
            Self::Text { text, .. } => {
                let end = text.char_indices().nth(KNOWN_BY).map(|(at, _)| at);
                end.map_or(text, |end| &text[..end])
            }
            Self::Steps { steps, .. } => {
                // Many thoughts are called the same.
                let work = steps.iter().find(|step| step.kind != StepKind::Thought);
                work.or(steps.first()).map_or("", |step| &step.title)
            }
            Self::Custom { .. } => return self.key(),
        };
        (discriminant(self), 0, words)
    }
}

/// The kind of a row with its number, or with what it says.
type Key<'a> = (Discriminant<Block>, u64, &'a str);

type CustomRow = Rc<dyn Fn(u64, &mut Window, &mut App) -> AnyElement>;

/// Markdown and its parsed form, by the number of the row or the step it is in.
type Texts = HashMap<u64, (SharedString, Entity<TextViewState>)>;

/// The same for a text that is drawn in pieces ([`pieces`]): by the row and the place of the
/// piece in it.
type PieceTexts = HashMap<(u64, usize), (SharedString, Entity<TextViewState>)>;

/// A part of what the agent said, as it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    /// Markdown.
    Words(String),
    /// The files of a task of a plan: what stands after `Files:` under its numbered line.
    Files(String),
}

/// A line that begins a numbered task: `3. Title` or `3) Title`.
fn is_numbered(line: &str) -> bool {
    let line = line.trim_start();
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    (1..=3).contains(&digits)
        && matches!(line.as_bytes().get(digits), Some(b'.' | b')'))
        && line[digits + 1..].starts_with(' ')
}

/// What stands after `Files:` in a line that is indented under a task; `None` for another line.
fn files_of(line: &str) -> Option<&str> {
    let inner = line.trim_start();
    let files = inner.strip_prefix("Files:").filter(|_| inner.len() < line.len())?;
    Some(files.trim()).filter(|files| !files.is_empty())
}

/// Whether [`pieces`] can find more than one piece: asked first, for every text.
fn has_files(text: &str) -> bool {
    text.contains("Files:") && pieces(text).len() > 1
}

/// The text of the agent in the pieces it is drawn in. A plan names the files of a task in a
/// line of its own under the task (`   Files: a.rs, b.rs`); markdown takes that line as more
/// words of the task and draws both as one line. Here it becomes a piece of its own, which is
/// drawn under the task in small quiet text. Only how it is drawn: the text stays as it is.
/// A text without such a line is one piece.
fn pieces(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut words = String::new();
    // In a block of code nothing is a task; `task`: the line before began one.
    let (mut fenced, mut task) = (false, false);
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        match files_of(bare).filter(|_| task && !fenced) {
            Some(files) => {
                pieces.push(Piece::Words(std::mem::take(&mut words).trim_end().to_string()));
                pieces.push(Piece::Files(files.to_string()));
                task = false;
            }
            None => {
                words.push_str(line);
                task = !fenced && is_numbered(bare);
            }
        }
    }
    if pieces.is_empty() {
        return vec![Piece::Words(words)];
    }
    if !words.trim().is_empty() {
        pieces.push(Piece::Words(words.trim_end().to_string()));
    }
    pieces
}

/// The transcript list.
pub struct ChatView {
    blocks: Vec<Block>,
    list: ListState,
    /// Where the agent works: what a path without a beginning is relative to.
    folder: Option<Arc<Path>>,
    /// What the agent said.
    texts: Texts,
    /// What the agent said in a text that names the files of tasks; parsed when it is drawn first.
    pieces: PieceTexts,
    /// What the user said, and what the opened steps show; parsed when it is drawn first.
    bubbles: Texts,
    details: Texts,
    /// What somebody else said, and what an opened line of the team shows; parsed when drawn.
    others: Texts,
    team: Texts,
    open_groups: HashSet<u64>,
    /// The opened lines of the team. Of their own: a line can have the number of a fold of steps.
    open_team: HashSet<u64>,
    open_steps: HashSet<u64>,
    whole_bubbles: HashSet<u64>,
    custom: Option<CustomRow>,
    /// Shown from its beginning and not followed since ([`Self::from_start`]): the way to the
    /// newest row is not offered, the reader has not left it.
    at_start: bool,
}

impl ChatView {
    /// An empty transcript that follows its end.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        // A long text is empty until it is parsed. Measured then for good, it would push away what
        // is read as soon as it comes into view.
        let chat = cx.weak_entity();
        list.set_item_measurement_readiness(move |ix, cx| {
            chat.upgrade().is_none_or(|chat| chat.read(cx).is_parsed(ix, cx))
        });
        Self {
            blocks: Vec::new(),
            list,
            folder: None,
            texts: HashMap::new(),
            pieces: HashMap::new(),
            bubbles: HashMap::new(),
            details: HashMap::new(),
            others: HashMap::new(),
            team: HashMap::new(),
            open_groups: HashSet::new(),
            open_team: HashSet::new(),
            open_steps: HashSet::new(),
            whole_bubbles: HashSet::new(),
            custom: None,
            at_start: false,
        }
    }

    /// Sets what draws [`Block::Custom`] rows.
    pub fn set_custom(&mut self, row: impl Fn(u64, &mut Window, &mut App) -> AnyElement + 'static) {
        self.custom = Some(Rc::new(row));
    }

    /// Sets the folder the agent works in, so that a link to `src/app.py` leads somewhere.
    pub fn set_folder(&mut self, folder: &str) {
        self.folder = (!folder.is_empty()).then(|| Path::new(folder).into());
    }

    /// Forgets everything: another conversation is shown.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.blocks.clear();
        self.folder = None;
        self.texts.clear();
        self.pieces.clear();
        self.bubbles.clear();
        self.details.clear();
        self.others.clear();
        self.team.clear();
        self.open_groups.clear();
        self.open_team.clear();
        self.open_steps.clear();
        self.whole_bubbles.clear();
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        self.at_start = false;
        cx.notify();
    }

    /// True when there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The reader is at the end and follows it: what comes in is read at once.
    pub fn follows_end(&self) -> bool {
        self.list.is_following_tail()
    }

    /// Follows the newest block again (after the user sent something).
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        self.at_start = false;
        cx.notify();
    }

    /// Shows the beginning and stays there until [`Self::follow`] is called: for a page whose
    /// own head is the first row.
    pub fn from_start(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        self.at_start = true;
        cx.notify();
    }

    fn is_parsed(&self, ix: usize, cx: &App) -> bool {
        let is_parsed = |texts: &Texts, id| texts.get(id).is_none_or(|(_, state)| !state.read(cx).is_parsing());
        match self.blocks.get(ix) {
            Some(Block::Text { id, .. }) => {
                let pieces = self.pieces.iter().filter(|((row, _), _)| row == id);
                is_parsed(&self.texts, id) && pieces.into_iter().all(|(_, (_, state))| !state.read(cx).is_parsing())
            }
            Some(Block::User { id, .. }) => is_parsed(&self.bubbles, id),
            Some(Block::Said { id, .. }) => is_parsed(&self.others, id),
            Some(Block::Team { id, .. }) => is_parsed(&self.team, id),
            Some(Block::Steps { steps, .. }) => steps.iter().all(|step| is_parsed(&self.details, &step.id)),
            _ => true,
        }
    }

    /// Replaces the transcript; only rows that differ are measured and drawn again.
    pub fn set_blocks(&mut self, blocks: Vec<Block>, cx: &mut Context<Self>) {
        if self.blocks != blocks {
            let kept = kept(&keys(&self.blocks, Block::key), &keys(&blocks, Block::key));
            self.replace(blocks, &kept, cx);
        }
    }

    /// The same when all rows have other numbers than before: they are known by what they say.
    pub fn set_blocks_anew(&mut self, blocks: Vec<Block>, cx: &mut Context<Self>) {
        let kept = kept(&keys(&self.blocks, Block::said), &keys(&blocks, Block::said));
        let numbers = Numbers::of(&self.blocks, &blocks, &kept);
        let moved =
            |open: &HashSet<u64>, to: &HashMap<u64, u64>| open.iter().filter_map(|id| to.get(id).copied()).collect();
        self.open_groups = moved(&self.open_groups, &numbers.groups);
        self.open_steps = moved(&self.open_steps, &numbers.steps);
        self.whole_bubbles = moved(&self.whole_bubbles, &numbers.bubbles);
        let texts = std::mem::take(&mut self.texts).into_iter();
        self.texts = texts
            .filter_map(|(id, text)| Some((*numbers.texts.get(&id)?, text)))
            .collect();
        // Little enough to be parsed again where it is drawn.
        self.pieces.clear();
        self.bubbles.clear();
        self.details.clear();
        self.others.clear();
        self.team.clear();
        self.open_team.clear();
        self.replace(blocks, &kept, cx);
    }

    fn replace(&mut self, blocks: Vec<Block>, kept: &[(usize, usize)], cx: &mut Context<Self>) {
        for block in &blocks {
            // A text that is drawn in pieces is parsed piece by piece, where it is drawn.
            if let Block::Text { id, text } = block
                && !has_files(text)
            {
                parsed(&mut self.texts, *id, text, cx);
            }
        }
        move_rows(&self.list, &self.blocks, &blocks, kept);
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
            Block::Pictures { id, files } => pictures(id, &files, &p),
            Block::Text { id, text } if has_files(&text) => self.in_pieces(id, &text, &p, cx),
            Block::Text { id, .. } => match self.texts.get(&id) {
                Some((_, state)) => words_in(state, self.folder.clone()).into_any_element(),
                None => div().into_any_element(),
            },
            Block::Steps { id, summary, steps } => self.steps(ix, id, summary, &steps, &p, cx),
            Block::Note { text, tone, .. } => note(text, tone, &p),
            Block::Run { id, text } => run(id, text, &p),
            Block::Custom { id, .. } => match self.custom.clone() {
                Some(row) => row(id, window, cx),
                None => div().into_any_element(),
            },
            Block::Said {
                id,
                who,
                agent,
                when,
                text,
            } => self.said(id, who, agent, when, text, &p, cx),
            Block::Team { id, count, text } => self.team(ix, id, count, text, &p, cx),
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

    /// What the agent said with the files of each task in a line of its own under the task
    /// ([`pieces`]). Every piece is a text view: all of it can be selected and copied.
    fn in_pieces(&mut self, id: u64, text: &str, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let font = StyleRefinement::default()
            .font_family(theme::FONT)
            .text_size(theme::LABEL)
            .line_height(relative(1.5))
            .text_color(p.dim);
        let rows = pieces(text).into_iter().enumerate().map(|(at, piece)| match piece {
            Piece::Words(words) => {
                let state = parsed_in(&mut self.pieces, (id, at), &words.into(), cx);
                words_in(&state, self.folder.clone()).into_any_element()
            }
            Piece::Files(files) => {
                let shown = as_written(&format!("Files: {files}"));
                let state = parsed_in(&mut self.pieces, (id, at), &shown, cx);
                div()
                    .w_full()
                    // Under the words of the task, not under its number.
                    .pl(TASK_INDENT)
                    .pb(theme::XS)
                    .text_size(theme::LABEL)
                    .line_height(relative(1.5))
                    .text_color(p.dim)
                    .child(verbatim(TextView::new(&state), font.clone()))
                    .into_any_element()
            }
        });
        v_flex().w_full().children(rows).into_any_element()
    }

    fn bubble(&mut self, ix: usize, id: u64, text: SharedString, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let short = shortened(&text);
        let whole = self.whole_bubbles.contains(&id);
        let shown = match &short {
            Some(short) if !whole => short.clone(),
            _ => text,
        };
        let shown = parsed(&mut self.bubbles, id, &as_written(&shown), cx);
        let font = StyleRefinement::default()
            .font_family(theme::FONT)
            .text_size(theme::MESSAGE_USER)
            .line_height(relative(1.85));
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
                    .child(verbatim(TextView::new(&shown), font))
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

    /// What somebody else said: the name over an outlined bubble on the left. The words are
    /// shown as they were written and can be selected; nothing in them is a link.
    #[allow(clippy::too_many_arguments)]
    fn said(
        &mut self,
        id: u64,
        who: SharedString,
        agent: bool,
        when: SharedString,
        text: SharedString,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = parsed(&mut self.others, id, &as_written(&text), cx);
        let font = StyleRefinement::default()
            .font_family(theme::FONT)
            .text_size(theme::MESSAGE_USER)
            .line_height(relative(1.85));
        let name = (!who.is_empty()).then(|| speaker_line(who, agent, when, p));
        v_flex()
            .w_full()
            .items_start()
            .gap(theme::XS)
            .children(name)
            .child(
                div()
                    .min_w_0()
                    .max_w(BUBBLE_WIDTH)
                    .px(px(14.))
                    .py(theme::SM)
                    .rounded(theme::RADIUS_CARD)
                    .border_1()
                    .border_color(p.hairline)
                    .bg(p.surface)
                    .text_size(theme::MESSAGE_USER)
                    .line_height(relative(1.85))
                    .child(verbatim(TextView::new(&shown), font)),
            )
            .into_any_element()
    }

    /// What the team said since the last turn: one folded line, and under it the text as the
    /// engine wrote it down.
    fn team(
        &mut self,
        ix: usize,
        id: u64,
        count: usize,
        text: SharedString,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open_team.contains(&id);
        let head = parts::fold_head(("team", id), team_label(count), "", open, p)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, |s| &mut s.open_team, id, cx)));
        let mut card = parts::fold_card(p).child(head);
        if open {
            let shown = parsed(&mut self.team, id, &as_written(&text), cx);
            let font = StyleRefinement::default()
                .font_family(theme::FONT)
                .text_size(theme::CAPTION)
                .line_height(relative(1.6))
                .text_color(p.dim);
            card = card.child(
                div()
                    .px(theme::MD)
                    .pb(theme::MD)
                    .text_size(theme::CAPTION)
                    .line_height(relative(1.6))
                    .text_color(p.dim)
                    .child(verbatim(TextView::new(&shown), font)),
            );
            // The row never passes a cut post off as the whole of what the agent was told.
            if team_is_cut(&text) {
                card = card.child(
                    div()
                        .px(theme::MD)
                        .pb(theme::MD)
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(TEAM_CUT),
                );
            }
        }
        card.into_any_element()
    }

    fn steps(
        &mut self,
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
            (None, [one]) if one.note != REFUSED => (one.kind.verb().into(), one_line(&one.title).into()),
            _ => (summary, "".into()),
        };
        let right = match (running, steps) {
            (Some(_), _) => Some(busy_dots(("steps-busy", id), p)),
            (None, [one]) if !one.note.is_empty() => Some(step_note(one.note.clone(), one.failed, p)),
            (None, _) if failed > 0 => Some(step_note(format!("{failed} failed").into(), true, p)),
            (None, _) => {
                let ended = steps.iter().rev().find(|s| s.note == STOPPED || s.note == REFUSED);
                ended.map(|step| step_note(step.note.clone(), false, p))
            }
        };
        let head = parts::fold_head(("steps", id), label, rest, open, p)
            .children(right)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, |s| &mut s.open_groups, id, cx)));
        let mut card = parts::fold_card(p).child(head);
        if open {
            card = card.child(match steps {
                [one] => {
                    let text = opened(one).unwrap_or_else(|| one.title.clone());
                    div()
                        .px(theme::MD)
                        .pb(theme::MD)
                        .child(self.detail_box(one.id, one.kind, text, p, cx))
                }
                many => v_flex()
                    .px(theme::ICON_GAP)
                    .pb(theme::ICON_GAP)
                    .children(many.iter().map(|step| self.step(ix, step, p, cx))),
            });
        }
        card.into_any_element()
    }

    fn step(&mut self, ix: usize, step: &Step, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = step.id;
        let open = self.open_steps.contains(&id);
        let opens = step.kind == StepKind::Command || step.detail.is_some();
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
            .when(opens, |s| {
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
                        s.font_family(mono).text_size(theme::LABEL)
                    })
                    .child(one_line(&step.title)),
            )
            .child(step_note(note, step.failed, p));
        let detail = open.then(|| opened(step)).flatten().map(|text| {
            let detail = self.detail_box(id, step.kind, text, p, cx);
            div().mx(theme::ICON_GAP).mb(theme::ICON_GAP).child(detail)
        });
        v_flex().w_full().child(row).children(detail).into_any_element()
    }

    /// A step's output, the change it made, or what the agent thought.
    fn detail_box(
        &mut self,
        id: u64,
        kind: StepKind,
        text: SharedString,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (name, mono) = (("step-detail", id), theme::mono(cx));
        if kind == StepKind::Edit && text.lines().any(|line| line.starts_with("@@")) {
            // The colours reach the sides: the scrolling part ends before the round corners.
            let lines = div().id(name).max_h(px(OUTPUT_HEIGHT)).overflow_y_scroll();
            return code_area(mono, p)
                .py(theme::SM)
                .child(lines.children(diff_lines(&text, p)))
                .into_any_element();
        }
        if kind == StepKind::Thought {
            let state = parsed(&mut self.details, id, &text, cx);
            return scroll_box(name, theme::FONT.into(), p)
                .child(markdown(&state, self.folder.clone()))
                .into_any_element();
        }
        let state = parsed(&mut self.details, id, &as_written(&text), cx);
        let font = code_font(StyleRefinement::default(), mono.clone(), p);
        scroll_box(name, mono, p)
            .child(verbatim(TextView::new(&state), font))
            .into_any_element()
    }
}

/// How many characters of a post the engine writes into the row of an issue's conversation.
const TEAM_POST_SHOWN: usize = 500;

/// What the opened row says when it has a post that the engine cut for it.
pub const TEAM_CUT: &str = "A line that ends with … is the start of a longer post: this row shows its first 500 \
                            characters. The agent got the whole post, and the channel on the Team page has it.";

/// The row has a post that is cut. The engine writes each post into one line, "who: words",
/// and cuts the words after 500 characters with "…": such a line has exactly that many
/// characters behind a ": " and ends with the mark. A shorter line is a whole post.
pub fn team_is_cut(text: &str) -> bool {
    let cut = |line: &str| {
        line.ends_with('…')
            && line
                .match_indices(": ")
                .any(|(at, mark)| line[at + mark.len()..].chars().count() == TEAM_POST_SHOWN + 1)
    };
    text.lines().any(cut)
}

/// The folded line of what the team said: "From the team · 3 new".
pub fn team_label(count: usize) -> SharedString {
    match count {
        0 => "From the team".into(),
        n => format!("From the team · {n} new").into(),
    }
}

/// The line over the words of somebody else: the mark of an agent, the name, the time.
fn speaker_line(who: SharedString, agent: bool, when: SharedString, p: &Palette) -> gpui::Div {
    h_flex()
        .max_w_full()
        .gap(theme::ICON_GAP)
        .pl(theme::XS)
        .text_size(theme::CAPTION)
        .when(agent, |s| {
            s.child(icons::dense::bot().size(px(12.)).flex_none().text_color(p.dim))
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(who),
        )
        .child(
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(when),
        )
}

/// The parsed form of `markdown`. One that only grew is not parsed from its beginning.
fn parsed(texts: &mut Texts, id: u64, markdown: &SharedString, cx: &mut App) -> Entity<TextViewState> {
    parsed_in(texts, id, markdown, cx)
}

fn parsed_in<K: std::hash::Hash + Eq>(
    texts: &mut HashMap<K, (SharedString, Entity<TextViewState>)>,
    id: K,
    markdown: &SharedString,
    cx: &mut App,
) -> Entity<TextViewState> {
    let (shown, state) = texts
        .entry(id)
        .or_insert_with(|| (markdown.clone(), cx.new(|cx| TextViewState::markdown(markdown, cx))));
    if shown != markdown {
        *shown = markdown.clone();
        state.update(cx, |state, cx| state.set_text(markdown, cx));
    }
    state.clone()
}

/// What a step shows when it is opened. A command comes first and whole: its row cuts it off.
fn opened(step: &Step) -> Option<SharedString> {
    match (step.kind, &step.detail) {
        (StepKind::Command, Some(output)) => Some(format!("$ {}\n\n{output}", step.title).into()),
        (StepKind::Command, None) => Some(format!("$ {}", step.title).into()),
        (_, detail) => detail.clone(),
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
        // Not at the end and not following: offer the way back. The list says `is_scrolled_to_end`
        // only when it has measured every row, and a long chat is never measured whole.
        let below = self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y;
        let behind = !self.at_start && !self.list.is_following_tail() && below > px(1.);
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
                                .child(icons::dense_kit(IconName::ArrowDown).size(px(12.)))
                                .on_click(cx.listener(|this, _, _, cx| this.follow(cx))),
                        ),
                )
            })
    }
}

/// The pictures of a message, where its words are.
fn pictures(id: u64, files: &[SharedString], p: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_end()
        .gap(theme::SM)
        .children(files.iter().enumerate().map(|(ix, file)| {
            let path = PathBuf::from(file.as_ref());
            div()
                .id(SharedString::from(format!("sent-picture-{id}-{ix}")))
                .cursor_pointer()
                .child(picture(&path, SENT_PICTURE, p))
                .tooltip(wide_tip(file.clone()))
                .on_click(move |_, _, cx| cx.reveal_path(&path))
        }))
        .into_any_element()
}

/// A picture file as a square, or an icon where the file is gone.
pub fn picture(file: &Path, size: Pixels, p: &Palette) -> AnyElement {
    let p = *p;
    let instead = move || {
        h_flex()
            .size_full()
            .justify_center()
            .rounded(theme::RADIUS_ROW)
            .bg(p.muted)
            .child(icons::image().size(px(18.)).text_color(p.dim))
            .into_any_element()
    };
    img(file.to_path_buf())
        .size(size)
        // Without it a tall picture is laid out as high as its own ratio makes it.
        .aspect_square()
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .object_fit(ObjectFit::Cover)
        .with_fallback(instead)
        .into_any_element()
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
    words_in(state, None)
}

fn words_in(state: &Entity<TextViewState>, folder: Option<Arc<Path>>) -> gpui::Div {
    div()
        .w_full()
        .text_size(theme::MESSAGE)
        .line_height(relative(1.9))
        .child(markdown(state, folder))
}

/// Markdown of an agent. Images are never loaded: the text can come from a repository or a pull
/// request, and fetching a picture would tell its server that (and what) was read here. For the
/// same reason its links go where [`Target`] says and nowhere else.
fn markdown(state: &Entity<TextViewState>, folder: Option<Arc<Path>>) -> TextView {
    let (drawn, hinted) = (folder.clone(), folder.clone());
    TextView::new(state)
        .selectable(true)
        .image_source(|_| ImageSource::Resource(Resource::Embedded("".into())))
        .link(move |link, _| {
            let leads = is_footnote(&link.url) || Target::of(&link.url, drawn.as_deref()).is_some();
            leads.then(|| link.clone())
        })
        .link_tooltip(move |url, window, cx| {
            let hint = Target::of(url, hinted.as_deref()).map(|target| target.hint());
            wide_tip(hint.unwrap_or_else(|| "Footnote".into()))(window, cx)
        })
        .on_link_click(move |url, click, _, cx| {
            // Every button of the mouse arrives here.
            if (click.standard_click() || click.is_middle_click())
                && let Some(target) = Target::of(url, folder.as_deref())
            {
                target.follow(cx);
            }
        })
}

/// The view follows these by itself, inside the text.
fn is_footnote(url: &str) -> bool {
    url.starts_with("#fn-") || url.starts_with("#fnref-")
}

/// Where a link in an agent's words leads.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// A page, for the browser.
    Page(String),
    /// A file, and the place in it as it was written (":12:5").
    File(PathBuf, String),
}

impl Target {
    /// Where `url` leads for an agent that works in `folder`. Its words can come from a page or a
    /// file that it read, so a stranger may have chosen the address: the browser gets web pages,
    /// a file is shown in the Finder and never opened, because opening one can run it, and any
    /// other address (`None`) would start whichever program takes it.
    fn of(url: &str, folder: Option<&Path>) -> Option<Self> {
        let url = url.trim_matches(|c: char| c.is_whitespace() || c.is_control());
        let (scheme, rest) = url.split_once(':').unwrap_or_default();
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            let host = rest.strip_prefix("//")?;
            let is_page = !host.is_empty() && !host.starts_with(['/', '\\', '?', '#']);
            return is_page.then(|| Self::Page(url.to_string()));
        }
        let path = if scheme.eq_ignore_ascii_case("file") {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            let path = path.strip_prefix("localhost").unwrap_or(path);
            // Behind "//" stands the computer the file is on.
            path.starts_with('/').then_some(path)?
        } else {
            url
        };
        let (path, place) = split_place(path);
        if path.is_empty() || path.starts_with(['#', '?']) || has_scheme(path) {
            return None;
        }
        let path = match path.strip_prefix("~/") {
            Some(path) => home_dir()?.join(path),
            None if path.starts_with('/') => PathBuf::from(path),
            None => folder?.join(path),
        };
        Some(Self::File(path, place.to_string()))
    }

    /// The whole address and what a click does: the text of a link can say anything.
    fn hint(&self) -> String {
        let (address, does) = match self {
            Self::Page(url) => (url.clone(), "Open in the browser"),
            Self::File(path, place) => (style::tilde(&path.to_string_lossy()) + place, "Show in Finder"),
        };
        match address.char_indices().nth(ADDRESS_CHARS) {
            Some((end, _)) => format!("{}…\n{does}", &address[..end]),
            None => format!("{address}\n{does}"),
        }
    }

    fn follow(self, cx: &mut App) {
        let path = match self {
            Self::Page(url) => return cx.open_url(&url),
            Self::File(path, _) => path,
        };
        // A space is written as it is, or as "%20".
        let decoded = PathBuf::from(percent_decode(&path.to_string_lossy()));
        match [&path, &decoded].into_iter().find(|path| path.exists()) {
            Some(file) => cx.reveal_path(file),
            None => {
                let text = format!("{} was not found", style::tilde(&path.to_string_lossy()));
                app_state(cx).update(cx, |state, cx| state.say(text, Tone::Dim, cx));
            }
        }
    }
}

/// Takes the place in a file off the end of its path: ":12", ":12:5", ":12-20", "#L12", "#L12-L20".
fn split_place(path: &str) -> (&str, &str) {
    let is_place = |place: &str, others: &[char]| {
        place.starts_with(|c: char| c.is_ascii_digit())
            && place.chars().all(|c| c.is_ascii_digit() || others.contains(&c))
    };
    if let Some((file, place)) = path.rsplit_once("#L")
        && is_place(place, &['L', 'C', '-'])
    {
        return path.split_at(file.len());
    }
    let mut end = path.len();
    for _ in 0..2 {
        match path[..end].rsplit_once(':') {
            Some((file, place)) if is_place(place, &['-']) => end = file.len(),
            _ => break,
        }
    }
    path.split_at(end)
}

/// Whether `address` begins like "vscode:" or "mailto:".
fn has_scheme(address: &str) -> bool {
    address.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// `text` in markdown that shows it as it was written: one block of code. Its fence is longer than
/// any in the text, and stays open so that a text that grows is still the same one.
fn as_written(text: &str) -> SharedString {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or_default();
    format!("{}\n{text}", "`".repeat(longest.max(2) + 1)).into()
}

/// Text of [`as_written`] in the `font` of its place. Only a text view can be selected and copied
/// from; of a block of code it keeps nothing but the text.
fn verbatim(text: TextView, font: StyleRefinement) -> TextView {
    let plain = font.p_0().border_0().rounded_none().bg(gpui::transparent_black());
    text.selectable(true).style(TextViewStyle::default().code_block(plain))
}

/// Output or code in a hairline box that scrolls on its own.
pub fn code_box(
    id: impl Into<ElementId>,
    text: SharedString,
    mono: SharedString,
    p: &Palette,
) -> gpui::Stateful<gpui::Div> {
    let text = TextView::markdown("text", as_written(&text));
    let font = code_font(StyleRefinement::default(), mono.clone(), p);
    scroll_box(id, mono, p).child(verbatim(text, font))
}

/// The same, as high as its text: for a place that scrolls by itself.
pub fn code(text: SharedString, mono: SharedString, p: &Palette) -> gpui::Div {
    code_area(mono, p).px(theme::MD).py(px(10.)).child(text)
}

fn scroll_box(id: impl Into<ElementId>, font: SharedString, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let area = code_area(font, p).px(theme::MD).py(px(10.));
    area.id(id).max_h(px(OUTPUT_HEIGHT)).overflow_y_scroll()
}

fn code_area(mono: SharedString, p: &Palette) -> gpui::Div {
    code_font(div().rounded(theme::RADIUS_ROW).bg(p.muted), mono, p)
}

fn code_font<T: Styled>(place: T, mono: SharedString, p: &Palette) -> T {
    place
        .font_family(mono)
        .text_size(theme::MONO)
        .line_height(relative(1.55))
        .text_color(p.dim)
}

/// What the lines of a diff do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// The file the next lines are in.
    File,
    /// Where the next lines are.
    Place,
    Added,
    Removed,
    Same,
}

/// The lines of a diff, neighbours that do the same together, and the name of a file once.
fn diff_parts(text: &str) -> Vec<(Mark, String)> {
    let mut parts: Vec<(Mark, String)> = Vec::new();
    let mut in_hunk = false;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        // A line "-- " that was taken out looks like the old name, but no new one follows it.
        let names = line
            .strip_prefix("--- ")
            .zip(lines.peek().and_then(|next| next.strip_prefix("+++ ")));
        if let Some((old, new)) = names {
            let name = if new == "/dev/null" { old } else { new };
            let name = name.strip_prefix("a/").or(name.strip_prefix("b/")).unwrap_or(name);
            parts.push((Mark::File, name.to_string()));
            in_hunk = false;
            lines.next();
            continue;
        }
        in_hunk = (in_hunk && !line.starts_with("diff --git ")) || line.starts_with("@@");
        let mark = match line.as_bytes().first() {
            Some(b'@') if line.starts_with("@@") => Mark::Place,
            Some(b'+') => Mark::Added,
            Some(b'-') => Mark::Removed,
            _ if in_hunk => Mark::Same,
            _ => Mark::Place,
        };
        match parts.last_mut() {
            Some((last, text)) if *last == mark => {
                text.push('\n');
                text.push_str(line);
            }
            _ => parts.push((mark, line.to_string())),
        }
    }
    parts
}

/// A change like [`code`], with what was added and taken out in their colours. The signs at the start
/// of the lines stay. A file is named only where there are more of them.
pub fn diff(text: &str, mono: SharedString, p: &Palette) -> gpui::Div {
    code_area(mono, p).py(theme::SM).children(diff_lines(text, p))
}

fn diff_lines(text: &str, p: &Palette) -> Vec<gpui::Div> {
    let parts = diff_parts(text);
    let files = parts.iter().filter(|(mark, _)| *mark == Mark::File).count();
    let parts = parts.into_iter().filter(|(mark, _)| *mark != Mark::File || files > 1);
    let lines = parts.map(|(mark, text)| {
        let part = div().w_full().px(theme::MD).child(text);
        match mark {
            Mark::File => part.pt(theme::SM).text_color(p.ink).font_weight(FontWeight::MEDIUM),
            Mark::Place => part.py(theme::XS),
            Mark::Added => part.bg(style::alpha(p.success, 0.1)).text_color(p.ink),
            Mark::Removed => part.bg(style::alpha(p.bad, 0.1)).text_color(p.ink),
            Mark::Same => part,
        }
    });
    lines.collect()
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
pub fn one_line(text: &str) -> String {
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

fn keys(blocks: &[Block], key: impl Fn(&Block) -> Key<'_>) -> Vec<Key<'_>> {
    blocks.iter().map(key).collect()
}

/// The rows of `old` that are in `new` too, each with its place in both: the longest series of them
/// in the same order.
fn kept<K: PartialEq>(old: &[K], new: &[K]) -> Vec<(usize, usize)> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let backwards = old[start..].iter().rev().zip(new[start..].iter().rev());
    let end = backwards.take_while(|(a, b)| a == b).count();
    let (old_end, new_end) = (old.len() - end, new.len() - end);
    // Between them the newest rows count: they are the ones on the screen.
    let old_from = start.max(old_end.saturating_sub(COMPARED));
    let new_from = start.max(new_end.saturating_sub(COMPARED));
    let (olds, news) = (&old[old_from..old_end], &new[new_from..new_end]);
    // `shared[a * width + b]` is how many rows `olds[a..]` and `news[b..]` have in common.
    let width = news.len() + 1;
    let mut shared = vec![0_u16; (olds.len() + 1) * width];
    for a in (0..olds.len()).rev() {
        for b in (0..news.len()).rev() {
            shared[a * width + b] = if olds[a] == news[b] {
                shared[(a + 1) * width + b + 1] + 1
            } else {
                shared[(a + 1) * width + b].max(shared[a * width + b + 1])
            };
        }
    }
    let mut rows: Vec<(usize, usize)> = (0..start).map(|ix| (ix, ix)).collect();
    let (mut a, mut b) = (0, 0);
    while a < olds.len() && b < news.len() {
        if olds[a] == news[b] {
            rows.push((old_from + a, new_from + b));
            (a, b) = (a + 1, b + 1);
        } else if shared[(a + 1) * width + b] >= shared[a * width + b + 1] {
            a += 1;
        } else {
            b += 1;
        }
    }
    rows.extend((0..end).map(|ix| (old_end + ix, new_end + ix)));
    rows
}

/// The new numbers of the rows that stayed, by their old ones, and of the steps in them.
#[derive(Debug, Default)]
struct Numbers {
    bubbles: HashMap<u64, u64>,
    texts: HashMap<u64, u64>,
    groups: HashMap<u64, u64>,
    steps: HashMap<u64, u64>,
}

impl Numbers {
    fn of(old: &[Block], new: &[Block], rows: &[(usize, usize)]) -> Self {
        let mut numbers = Self::default();
        for &(was, is) in rows {
            let same = match (&old[was], &new[is]) {
                (Block::User { .. }, _) => &mut numbers.bubbles,
                (Block::Text { .. }, _) => &mut numbers.texts,
                (Block::Steps { steps: before, .. }, Block::Steps { steps: after, .. }) => {
                    let titles = |steps: &[Step]| steps.iter().map(|step| step.title.clone()).collect::<Vec<_>>();
                    let steps = kept(&titles(before), &titles(after)).into_iter();
                    numbers
                        .steps
                        .extend(steps.map(|(was, is)| (before[was].id, after[is].id)));
                    &mut numbers.groups
                }
                _ => continue,
            };
            same.insert(old[was].key().1, new[is].key().1);
        }
        numbers
    }
}

/// Tells the list which rows are new and which are gone. One that stayed is measured again when it
/// looks different, and never replaced: the list would show the row that is read from its top.
fn move_rows(list: &ListState, old: &[Block], new: &[Block], kept: &[(usize, usize)]) {
    let replace = |gone: Range<usize>, came: Range<usize>| {
        if !gone.is_empty() || !came.is_empty() {
            list.splice(gone, came.len());
        }
    };
    // The first and the last row have more room around them.
    let ends = |ix: usize, count: usize| (ix == 0, ix + 1 == count);
    // From the end, so that the places before it still hold.
    let (mut old_end, mut new_end) = (old.len(), new.len());
    for &(was, is) in kept.iter().rev() {
        replace(was + 1..old_end, is + 1..new_end);
        if old[was] != new[is] || ends(was, old.len()) != ends(is, new.len()) {
            list.remeasure_items(was..was + 1);
        }
        (old_end, new_end) = (was, is);
    }
    replace(0..old_end, 0..new_end);
}

#[cfg(test)]
mod tests {
    use gpui::ListOffset;

    use super::*;

    fn text(id: u64, text: &str) -> Block {
        Block::Text {
            id,
            text: text.to_string().into(),
        }
    }

    #[test]
    fn the_row_of_the_team_says_when_a_post_is_cut_in_it() {
        // As the engine writes the row: a line for each post, a long one cut after 500 characters.
        let long: String = "é".repeat(500);
        let cut = format!("Bat: Short.\nSaraa [note]: {long}…\nChanged on both sides: src/a.rs");
        assert!(team_is_cut(&cut));
        // A whole post, also one that ends with the mark or is long.
        assert!(!team_is_cut("Bat: Short.\nSaraa: Wait…"));
        assert!(!team_is_cut(&format!("Bat: {long}")));
        assert!(!team_is_cut(&format!("Bat: {}…", "a".repeat(120))));
        assert!(!team_is_cut(""));
        // The words say what is missing here and where the whole post is.
        assert!(TEAM_CUT.contains("first 500 characters"));
        assert!(TEAM_CUT.contains("The agent got the whole post") && TEAM_CUT.contains("Team page"));
    }

    #[test]
    fn the_files_of_a_task_are_a_piece_of_their_own() {
        let words = |text: &str| Piece::Words(text.into());
        let files = |text: &str| Piece::Files(text.into());
        let plan = "### Goal\nCharge once.\n\n## Tasks\n1. Read the state\n   Files: apps/web/src/api/orders.ts\n\
                    2. Show it\n   Files: a.tsx, b.tsx\n3. Tests\n\nThat is all.\n";
        assert_eq!(
            pieces(plan),
            [
                words("### Goal\nCharge once.\n\n## Tasks\n1. Read the state"),
                files("apps/web/src/api/orders.ts"),
                words("2. Show it"),
                files("a.tsx, b.tsx"),
                words("3. Tests\n\nThat is all."),
            ]
        );
        assert!(has_files(plan));
        // Nothing of the text is lost or changed but the line ends around a piece.
        let again: Vec<String> = pieces(plan)
            .into_iter()
            .map(|piece| match piece {
                Piece::Words(text) => text,
                Piece::Files(text) => format!("   Files: {text}"),
            })
            .collect();
        assert_eq!(again.join("\n"), plan.trim_end());
        // A text that grows: the line that is being written is the last piece.
        assert_eq!(pieces("1. One\n   Files: a.rs")[1], files("a.rs"));

        // Any other text is one piece, as it is: it is drawn as before.
        for text in [
            "",
            "Files: a.rs is where it is.",
            "1. One\nFiles: a.rs\n",
            "Some words\n   Files: a.rs\n",
            "1. One\n\n   Files: a.rs\n",
            "1. One\n   Files:\n",
            "```\n1. One\n   Files: a.rs\n```\n",
            "- One\n  Files: a.rs\n",
        ] {
            assert_eq!(pieces(text), [words(text)], "{text:?}");
            assert!(!has_files(text), "{text:?}");
        }
        assert!(is_numbered("12) Twelve") && is_numbered("  3. Three"));
        assert!(!is_numbered("3.Three") && !is_numbered("1234. Year") && !is_numbered(". One"));
    }

    #[test]
    fn the_rows_that_stayed_are_found() {
        let kept = |old: &str, new: &str| {
            let rows = |text: &str| text.chars().collect::<Vec<_>>();
            let (old, new) = (rows(old), rows(new));
            let kept = kept(&old, &new);
            assert!(kept.iter().all(|&(was, is)| old[was] == new[is]));
            assert!(kept.is_sorted_by(|a, b| a.0 < b.0 && a.1 < b.1));
            kept.iter().map(|&(was, _)| old[was]).collect::<String>()
        };
        assert_eq!(kept("abc", "abc"), "abc");
        assert_eq!(kept("abc", "abcd"), "abc");
        assert_eq!(kept("abcd", "abd"), "abd", "one went away");
        assert_eq!(kept("abcd", "xaybcz"), "abc");
        assert_eq!(kept("abc", ""), "");
        assert_eq!(kept("", "abc"), "");
        assert_eq!(kept("abc", "xyz"), "");
        // The same row twice: the beginning and the end never overlap.
        assert_eq!(kept("aa", "a"), "a");
        assert_eq!(kept("a", "aa"), "a");
        // Rows that come again do not lead astray.
        assert_eq!(kept("1t2t3t4", "t2t3t4"), "t2t3t4");
        assert_eq!(kept("n1tn2t3n", "1t2t34"), "1t2t3");
    }

    /// Where the list is after the rows `old` became `new`: it stood 120 px into the row `at`.
    fn place(old: &[Block], new: &[Block], at: usize, key: fn(&Block) -> Key<'_>) -> (usize, f32) {
        let list = ListState::new(old.len(), ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        list.scroll_to(ListOffset {
            item_ix: at,
            offset_in_item: px(120.),
        });
        move_rows(&list, old, new, &kept(&keys(old, key), &keys(new, key)));
        assert_eq!(list.item_count(), new.len());
        assert!(!list.is_following_tail());
        let top = list.logical_scroll_top();
        (top.item_ix, f32::from(top.offset_in_item))
    }

    #[test]
    fn what_is_read_stays_where_it_is() {
        let place = |old: &[Block], new: &[Block], at| place(old, new, at, Block::key);
        let old = [text(1, "a"), text(2, "b"), text(3, "c"), text(4, "d")];
        let mut grown = old.to_vec();
        grown[1] = text(2, "b, and more");
        assert_eq!(place(&old, &grown, 1), (1, 120.), "the row itself grows");
        assert_eq!(place(&old, &grown, 2), (2, 120.), "the row above grows");
        assert_eq!(place(&old, &grown, 0), (0, 120.), "a row below grows");
        let more = [&old[..], &[text(5, "e"), text(6, "f")]].concat();
        assert_eq!(place(&old, &more, 3), (3, 120.), "rows come at the end");
        let step = Block::Steps {
            id: 2,
            summary: "Ran a command".into(),
            steps: Vec::new(),
        };
        let between = [&old[..2], &[step], &old[2..]].concat();
        assert_eq!(place(&old, &between, 2), (3, 120.), "a row comes above");
        assert_eq!(place(&between, &old, 3), (2, 120.), "a row above goes away");
        // One went away above, and the last one grew: both at once.
        let mut both = old[1..].to_vec();
        both[2] = text(4, "d, and more");
        assert_eq!(place(&old, &both, 2), (1, 120.));
        assert_eq!(place(&old, &both, 3), (2, 120.));
        // The row itself went away: what came after it stands there.
        assert_eq!(place(&old, &both, 0), (0, 0.));
    }

    fn user(id: u64, text: &str) -> Block {
        Block::User {
            id,
            text: text.to_string().into(),
        }
    }

    fn steps(id: u64, titles: &[&str]) -> Block {
        let step = |(ix, title): (usize, &&str)| Step {
            id: id + ix as u64,
            kind: match title.strip_prefix("$ ") {
                Some(_) => StepKind::Command,
                None => StepKind::Thought,
            },
            title: title.to_string().into(),
            note: "".into(),
            detail: None,
            failed: false,
            running_since: None,
        };
        Block::Steps {
            id,
            summary: "".into(),
            steps: titles.iter().enumerate().map(step).collect(),
        }
    }

    #[test]
    fn rows_that_were_numbered_anew_are_known_by_their_words() {
        let note = |id, text: &str| Block::Note {
            id,
            text: text.to_string().into(),
            tone: Tone::Dim,
        };
        let answer = "It is in the loader, which reads the file twice and keeps the second one. ".repeat(3);
        let old = [
            user(1, "Why?"),
            steps(2, &["Thinking", "$ rg load"]),
            note(4, "Reconnecting…"),
            text(5, &answer),
            user(6, "Go on"),
            steps(7, &["Thinking", "$ cargo test"]),
            text(9, "Do"),
        ];
        // As the daemon reads them again: without the note, and the last answer is whole.
        let new = [
            note(u64::MAX, "The beginning of this chat is not shown."),
            user(1, "Why?"),
            steps(2, &["$ rg load"]),
            text(3, &format!("{answer} And more.")),
            user(4, "Go on"),
            steps(5, &["Thinking", "Checking it", "$ cargo test"]),
            text(8, "Done."),
        ];
        let place = |at| place(&old, &new, at, Block::said);
        assert_eq!(place(0), (1, 120.));
        assert_eq!(place(3), (3, 120.));
        assert_eq!(place(5), (5, 120.));
        assert_eq!(place(2), (3, 0.), "a row that is not there any more");

        let rows = kept(&keys(&old, Block::said), &keys(&new, Block::said));
        let numbers = Numbers::of(&old, &new, &rows);
        assert_eq!(numbers.bubbles, HashMap::from([(1, 1), (6, 4)]));
        assert_eq!(numbers.texts, HashMap::from([(5, 3)]));
        assert_eq!(numbers.groups, HashMap::from([(2, 2), (7, 5)]));
        assert_eq!(numbers.steps, HashMap::from([(3, 2), (7, 5), (8, 7)]));
    }

    fn page(url: &str) -> Option<Target> {
        Some(Target::Page(url.into()))
    }

    fn file(path: &str, place: &str) -> Option<Target> {
        Some(Target::File(path.into(), place.into()))
    }

    #[test]
    fn only_web_pages_are_opened() {
        let folder = Some(Path::new("/repo"));
        for url in [
            "https://example.com",
            "http://127.0.0.1:3000/a?b=1#c",
            "HTTPS://Example.com:8443/a:12",
            "https://example.com/a%20b",
        ] {
            assert_eq!(Target::of(url, folder), page(url), "{url}");
        }
        // What was looked at is what is opened.
        assert_eq!(
            Target::of(" \u{1}\thttps://example.com\n", folder),
            page("https://example.com")
        );
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            " x-apple.systempreferences:com.apple.preference.security",
            "vscode://file/repo/app.py",
            "vscode:/repo/app.py:12",
            "mailto:a@b.c?attach=/etc/hosts",
            "data:text/html,x",
            "smb://host/share",
            "ssh://host",
            "itms-services://?action=download-manifest",
            "https:example.com",
            "https:/example.com",
            "https://",
            "https:///etc/hosts",
            "https:\\\\host",
            "#heading",
            "?q",
            ":12",
            "",
            "  ",
        ] {
            assert_eq!(Target::of(url, folder), None, "{url}");
        }
        // A scheme that hides itself is a file that does not exist.
        for url in [
            "java\tscript:alert(1)",
            "%66ile:///a.command",
            "fi\u{200b}le:///a.command",
        ] {
            assert!(matches!(Target::of(url, folder), Some(Target::File(path, _)) if path.starts_with("/repo")));
        }
    }

    #[test]
    fn a_file_is_found_however_it_is_written() {
        let folder = Some(Path::new("/repo"));
        for (url, path, place) in [
            ("/abs/app.py", "/abs/app.py", ""),
            ("/abs/app.py:12", "/abs/app.py", ":12"),
            ("/abs/app.py:12:5", "/abs/app.py", ":12:5"),
            ("/abs/app.py:12-20", "/abs/app.py", ":12-20"),
            ("/abs/app.py#L12", "/abs/app.py", "#L12"),
            ("/abs/app.py#L12-L20", "/abs/app.py", "#L12-L20"),
            ("/abs/My Project/app.py:3", "/abs/My Project/app.py", ":3"),
            ("/abs/a:b.txt", "/abs/a:b.txt", ""),
            ("/abs/c#Lib.cs", "/abs/c#Lib.cs", ""),
            ("src/app.py", "/repo/src/app.py", ""),
            ("./src/app.py:12", "/repo/./src/app.py", ":12"),
            ("app.py:12", "/repo/app.py", ":12"),
            ("Makefile:3", "/repo/Makefile", ":3"),
            ("file:///abs/app.py:12", "/abs/app.py", ":12"),
            ("FILE:///abs/run.command", "/abs/run.command", ""),
            ("file:/abs/app.py", "/abs/app.py", ""),
            ("file://localhost/abs/app.py", "/abs/app.py", ""),
        ] {
            assert_eq!(Target::of(url, folder), file(path, place), "{url}");
        }
        // On another computer, or from nowhere.
        for url in ["file://host/share/app.py", "file:app.py", "file:"] {
            assert_eq!(Target::of(url, folder), None, "{url}");
        }
        assert_eq!(Target::of("src/app.py:12", None), None);
        assert_eq!(Target::of("/abs/app.py:12", None), file("/abs/app.py", ":12"));
        let home = home_dir().unwrap();
        assert_eq!(
            Target::of("~/notes.md", None),
            file(&home.join("notes.md").to_string_lossy(), "")
        );
    }

    #[test]
    fn a_link_says_where_it_leads() {
        assert_eq!(
            page("https://example.com/a").unwrap().hint(),
            "https://example.com/a\nOpen in the browser"
        );
        assert_eq!(
            file("/abs/app.py", ":12").unwrap().hint(),
            "/abs/app.py:12\nShow in Finder"
        );
        let long = page(&format!("https://example.com/{}", "ü".repeat(5_000)))
            .unwrap()
            .hint();
        assert!(long.starts_with("https://example.com/ü") && long.chars().count() < ADDRESS_CHARS + 30);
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
    fn a_text_is_shown_as_it_was_written() {
        assert_eq!(as_written("# no title"), "```\n# no title");
        assert_eq!(as_written(""), "```\n");
        // A fence in the text does not end it.
        assert_eq!(as_written("```rust\nx\n```"), "````\n```rust\nx\n```");
        assert_eq!(as_written("a ````` b"), "``````\na ````` b");
        // A text that grew goes on where it ended, and what was selected in it stays.
        assert!(as_written("one\ntwo").starts_with(as_written("one").as_ref()));
    }

    #[test]
    fn an_opened_command_is_whole() {
        let Block::Steps { mut steps, .. } = steps(1, &["$ cargo test", "Thinking"]) else {
            unreachable!()
        };
        let shown = |step: &Step| opened(step).map(|text| text.to_string());
        steps[0].title = "cargo test".into();
        assert_eq!(shown(&steps[0]), Some("$ cargo test".into()), "it said nothing");
        assert_eq!(shown(&steps[1]), None);
        for step in &mut steps {
            step.detail = Some("ok".into());
        }
        assert_eq!(shown(&steps[0]), Some("$ cargo test\n\nok".into()));
        assert_eq!(shown(&steps[1]), Some("ok".into()));
    }

    #[test]
    fn a_diff_is_read_line_by_line() {
        let marks = |text: &str| -> Vec<(Mark, usize)> {
            diff_parts(text).iter().map(|(m, t)| (*m, t.lines().count())).collect()
        };
        let text =
            "--- a/shop.sql\n+++ b/shop.sql\n@@ -1,3 +1,3 @@\n select 1;\n--- old note\n+-- new note\n+-- more\n";
        assert_eq!(
            marks(text),
            [
                (Mark::File, 1),
                (Mark::Place, 1),
                (Mark::Same, 1),
                (Mark::Removed, 1),
                (Mark::Added, 2)
            ],
            "a comment that was taken out is no file name"
        );
        // Two files, and a new one without places.
        let text = "a.rs\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/b.rs b/b.rs\nnew file\n+fn b() {}";
        let kinds: Vec<Mark> = marks(text).iter().map(|(mark, _)| *mark).collect();
        assert_eq!(
            kinds,
            [Mark::Place, Mark::Removed, Mark::Added, Mark::Place, Mark::Added]
        );
        assert_eq!(diff_parts(""), []);
        let name = |text: &str| diff_parts(text)[0].1.clone();
        assert_eq!(name("--- /dev/null\n+++ b/new.md\n@@ -0,0 +1 @@\n+x"), "new.md");
        assert_eq!(name("--- a/old.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-x"), "old.md");
        assert_eq!(name("--- a/x.rs\n+++ b/y.rs\n"), "y.rs", "renamed");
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

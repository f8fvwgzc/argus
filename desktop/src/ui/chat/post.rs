//! A post of a workspace in a conversation: what a person or an agent said to the team.
//!
//! ```text
//!  Bat  14:02
//!  ╭ @saraa-agent where is the login checked? #fix-login ╮
//!  bot Saraa's agent  Claude  14:03
//!  answers Bat: where is the login checked?
//!  ╭ In `api src/auth.ts:42` the cookie is set. ╮
//!   3 files · Show changes
//! ```
//!
//! The words are a teammate's or of a teammate's agent: nothing in them is loaded, and no
//! address in them is a link. Only what the engine found in the text leads somewhere: the names
//! behind `@` and the branches behind `#`, which are links of this app ([`Go`]).

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, FontWeight, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _,
    Resource, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, div, px, relative,
};
use gpui_component::text::TextView;
use gpui_component::{h_flex, v_flex};

use super::{BUBBLE_PAD, ChatView, as_written, bubble_width, parsed, verbatim};
use crate::theme::{self, Palette};
use crate::ui::icons;
use crate::ui::widgets::wide_tip;

/// How many lines of a post show before it is opened, and how many characters.
const LINES: usize = 12;
const CHARS: usize = 1_400;

/// Where something in a post leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    /// The page of a branch, by its id.
    Branch(String),
    /// The page of a branch, with the changes of a member's agent (`true`) or of the member.
    Changes {
        branch: String,
        member: String,
        agent: bool,
    },
    /// The members of the workspace.
    People,
    /// The post with this number.
    Post(u64),
    /// A web page: the pull request the engine told the address of.
    Web(String),
}

const BRANCH: &str = "argus:branch/";
const PEOPLE: &str = "argus:people";

impl Go {
    /// The address a name in a text gets.
    pub fn address(&self) -> Option<String> {
        match self {
            Self::Branch(id) => Some(format!("{BRANCH}{id}")),
            Self::People => Some(PEOPLE.into()),
            _ => None,
        }
    }

    /// Where an address in a text leads: nowhere, unless this app made it.
    fn of(address: &str) -> Option<Self> {
        match address.strip_prefix(BRANCH) {
            Some(id) => Some(Self::Branch(id.to_string())),
            None if address == PEOPLE => Some(Self::People),
            None => None,
        }
    }

    fn hint(&self) -> &'static str {
        match self {
            Self::Branch(_) => "Open the branch",
            Self::Changes { .. } => "Show the changes",
            Self::People => "Open People",
            Self::Post(_) => "Go to the post",
            Self::Web(_) => "Open it in the browser",
        }
    }
}

/// What the way of [`ChatView`] does with a [`Go`].
pub(super) type Way = Rc<dyn Fn(Go, &mut Window, &mut App)>;

/// A post as it is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TeamPost {
    /// The line over the words; empty when the row before is by the same speaker, and for the
    /// person at this computer.
    pub who: SharedString,
    /// Small behind the name: the program of an agent.
    pub by: SharedString,
    pub agent: bool,
    pub when: SharedString,
    /// The words of the person at this computer stand at the right.
    pub mine: bool,
    /// What it answers, and the number of that post while the channel has it.
    pub answers: Option<(SharedString, Option<u64>)>,
    /// What is said. `markdown`: made by [`marked`]; else it is shown as it was written.
    pub text: SharedString,
    pub markdown: bool,
    /// Under the words: what was done, and where it leads.
    pub foot: Vec<(SharedString, Option<Go>)>,
}

/// A name in a text: where it begins, how long it is (in characters), and where it leads.
pub type Name = (usize, usize, Go);

/// The characters of `text` in Markdown that shows them as they are. `begins`: it stands at the
/// beginning of a line.
fn escaped(text: &str, mut begins: bool) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for letter in text.chars() {
        match letter {
            '\n' => out.push_str("\\\n"),
            // Spaces at the beginning of a line would go.
            ' ' if begins => out.push('\u{a0}'),
            '\t' if begins => out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}"),
            c if c.is_ascii_punctuation() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
        begins = letter == '\n' || (begins && matches!(letter, ' ' | '\t'));
    }
    out
}

/// A text as Markdown with its names as links of this app. `markdown`: the text is Markdown
/// already (an agent's); else every sign in it is shown as it was written.
pub fn marked(text: &str, names: &[Name], markdown: bool) -> String {
    let letters: Vec<char> = text.chars().collect();
    let mut names: Vec<&Name> = names.iter().collect();
    names.sort_by_key(|(at, ..)| *at);
    let part = |from: usize, to: usize| -> String {
        let part: String = letters[from..to].iter().collect();
        let begins = from.checked_sub(1).is_none_or(|before| letters[before] == '\n');
        if markdown { part } else { escaped(&part, begins) }
    };
    let (mut out, mut from) = (String::new(), 0);
    for (at, len, go) in names {
        let (at, end) = (*at, at.saturating_add(*len));
        let Some(address) = go.address().filter(|_| at >= from && *len > 0 && end <= letters.len()) else {
            continue;
        };
        let name: String = letters[at..end].iter().collect();
        // A break between two names is a line of its own in both kinds of text.
        out.push_str(&part(from, at));
        out.push_str(&format!("[{}]({address})", escaped(&name, false)));
        from = end;
    }
    out.push_str(&part(from, letters.len()));
    // A break at the very end would be a sign of its own.
    out.trim_end_matches(['\\', '\n']).to_string()
}

/// The text of a person as it reads: what [`marked`] wrote (without `markdown`) with neither its
/// signs nor the addresses of the names.
fn plain(marked: &str) -> String {
    let mut out = String::with_capacity(marked.len());
    let mut letters = marked.chars();
    while let Some(letter) = letters.next() {
        match letter {
            // A sign of the text itself, or a break.
            '\\' => out.extend(letters.next()),
            '[' => {}
            // Every other bracket has a stroke before it: this one ends a name.
            ']' => {
                letters.by_ref().find(|letter| *letter == ')');
            }
            c => out.push(c),
        }
    }
    out
}

/// The first lines of a long text, or `None` when it is short enough to show whole.
fn first_lines(text: &str) -> Option<String> {
    let by_lines = text.match_indices('\n').nth(LINES - 1).map(|(at, _)| at);
    let by_chars = text.char_indices().nth(CHARS).map(|(at, _)| {
        // Not in the middle of a word, a name or a link.
        text[..at].rfind(char::is_whitespace).unwrap_or(at)
    });
    let end = match (by_lines, by_chars) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    Some(format!("{}…", text[..end].trim_end_matches(['\\', '\n', ' '])))
}

impl ChatView {
    /// Sets what happens with a click on something that leads out of a post.
    pub fn set_way(&mut self, way: impl Fn(Go, &mut Window, &mut App) + 'static) {
        self.way = Some(Rc::new(way));
    }

    /// Scrolls to the post with this number.
    fn show_post(&mut self, number: u64, cx: &mut Context<Self>) {
        let found = |block: &super::Block| matches!(block, super::Block::Post { id, .. } if *id == number);
        if let Some(at) = self.blocks.iter().position(found) {
            self.list.pause_following_tail();
            self.list.scroll_to(gpui::ListOffset {
                item_ix: at,
                offset_in_item: px(0.),
            });
            cx.notify();
        }
    }

    fn goes(&self, go: Go, cx: &Context<Self>) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let (way, chat) = (self.way.clone(), cx.weak_entity());
        move |_, window, cx| match (&go, &way) {
            (Go::Post(number), _) => {
                chat.update(cx, |chat, cx| chat.show_post(*number, cx)).ok();
            }
            (_, Some(way)) => way(go.clone(), window, cx),
            _ => {}
        }
    }

    pub(super) fn post(
        &mut self,
        ix: usize,
        id: u64,
        post: &TeamPost,
        p: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let short = first_lines(&post.text);
        let whole = self.whole_posts.contains(&id);
        let shown: SharedString = match &short {
            Some(short) if !whole => short.clone().into(),
            _ => post.text.clone(),
        };
        // An agent's answer takes the whole reading width: its lines are longer than one, and a list
        // or a block of code in it needs the room. What a person wrote is as wide as its words.
        let wide = (!post.agent).then(|| {
            let text = if post.markdown {
                plain(&shown)
            } else {
                shown.to_string()
            };
            bubble_width(&text, theme::MESSAGE_USER, window.text_system())
        });
        let shown = if post.markdown { shown } else { as_written(&shown) };
        let state = parsed(&mut self.others, id, &shown, cx);
        let size = if post.agent {
            theme::MESSAGE
        } else {
            theme::MESSAGE_USER
        };
        let words = match post.markdown {
            true => {
                let chat = cx.weak_entity();
                TextView::new(&state)
                    .selectable(true)
                    .image_source(|_| ImageSource::Resource(Resource::Embedded("".into())))
                    .link(|link, _| Go::of(&link.url).is_some().then(|| link.clone()))
                    .link_tooltip(|url, window, cx| wide_tip(Go::of(url).map_or("", |go| go.hint()))(window, cx))
                    .on_link_click(move |url, click, window, cx| {
                        let Some(go) = Go::of(url).filter(|_| click.standard_click()) else {
                            return;
                        };
                        let way = chat.read_with(cx, |chat, _| chat.way.clone()).ok().flatten();
                        if let Some(way) = way {
                            way(go, window, cx);
                        }
                    })
            }
            false => {
                let font = StyleRefinement::default()
                    .font_family(theme::FONT)
                    .text_size(size)
                    .line_height(relative(1.85));
                verbatim(TextView::new(&state), font)
            }
        };
        let more = short.is_some().then(|| {
            div()
                .id(("post-more", id))
                .cursor_pointer()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(if whole { "Show less" } else { "Show all" })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, |s| &mut s.whole_posts, id, cx)))
        });
        let bubble = v_flex()
            .min_w_0()
            .map(|s| match wide {
                Some(wide) => s.w(wide).max_w_full(),
                None => s.w_full().max_w(theme::READING_WIDTH),
            })
            .px(BUBBLE_PAD)
            .py(theme::SM)
            .gap(theme::XS)
            .rounded(theme::RADIUS_CARD)
            .map(|s| match post.mine {
                true => s.bg(p.muted),
                false => s.border_1().border_color(p.hairline).bg(p.surface),
            })
            .text_size(size)
            .line_height(relative(1.85))
            .child(words)
            .children(more);
        let name = (!post.who.is_empty()).then(|| speaker(post, p));
        let answers = post.answers.as_ref().map(|(line, number)| {
            let line = div()
                .id(("post-answers", id))
                .max_w_full()
                .pl(theme::XS)
                .truncate()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(line.clone());
            match number {
                Some(number) => line
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .tooltip(wide_tip(Go::Post(*number).hint()))
                    .on_click(self.goes(Go::Post(*number), cx)),
                None => line,
            }
        });
        let foot: Vec<AnyElement> = post
            .foot
            .iter()
            .enumerate()
            .map(|(at, (text, go))| {
                let part = div()
                    .id(SharedString::from(format!("post-foot-{id}-{at}")))
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(text.clone());
                match go {
                    Some(go) => part
                        .cursor_pointer()
                        .text_color(p.accent)
                        .hover(|s| s.underline())
                        .tooltip(wide_tip(go.hint()))
                        .on_click(self.goes(go.clone(), cx)),
                    None => part,
                }
                .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .gap(theme::XS)
            .map(|s| if post.mine { s.items_end() } else { s.items_start() })
            .children(name)
            .children(answers)
            .child(bubble)
            .when(!foot.is_empty(), |s| {
                s.child(h_flex().flex_wrap().pl(theme::XS).gap(theme::MD).children(foot))
            })
            .into_any_element()
    }
}

/// The line over the words: the mark of an agent, the name, its program, the time.
fn speaker(post: &TeamPost, p: &Palette) -> gpui::Div {
    let small = |text: &SharedString| {
        div()
            .flex_none()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .font_features(theme::tabular())
            .child(text.clone())
    };
    h_flex()
        .max_w_full()
        .gap(theme::ICON_GAP)
        .pl(theme::XS)
        .text_size(theme::CAPTION)
        .when(post.agent, |s| {
            s.child(icons::dense::bot().size(px(12.)).flex_none().text_color(p.dim))
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(post.who.clone()),
        )
        .when(!post.by.is_empty(), |s| s.child(small(&post.by)))
        .child(small(&post.when))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_of_a_person_shows_every_sign_as_it_was_written() {
        assert_eq!(marked("a *b* <c>", &[], false), "a \\*b\\* \\<c\\>");
        assert_eq!(marked("one\n  two", &[], false), "one\\\n\u{a0}\u{a0}two");
        // No address becomes a link, whatever stands around it.
        assert_eq!(
            marked("[x](https://x.dev)", &[], false),
            "\\[x\\]\\(https\\:\\/\\/x\\.dev\\)"
        );
        // Markdown of an agent stays as it is.
        assert_eq!(
            marked("In `api src/auth.ts:42`.\n", &[], true),
            "In `api src/auth.ts:42`."
        );
    }

    #[test]
    fn the_names_the_engine_found_lead_somewhere_and_nothing_else_does() {
        let text = "@saraa-agent, see #fix-login 田中 #fix-login";
        let names = [
            (18, 10, Go::Branch("b_1".into())),
            (0, 12, Go::People),
            // Past the end, or over another name: left as it is.
            (400, 4, Go::People),
            (19, 3, Go::People),
        ];
        assert_eq!(
            marked(text, &names, false),
            "[\\@saraa\\-agent](argus:people)\\, see [\\#fix\\-login](argus:branch/b_1) 田中 \\#fix\\-login"
        );
        assert_eq!(Go::of("argus:branch/b_1"), Some(Go::Branch("b_1".into())));
        assert_eq!(Go::of("argus:people"), Some(Go::People));
        for address in ["https://x.dev", "file:///etc/hosts", "argus:other", "javascript:x"] {
            assert_eq!(Go::of(address), None, "{address}");
        }
    }

    #[test]
    fn the_width_of_a_text_is_that_of_its_words_alone() {
        let text = "@saraa-agent, see [#fix-login] (now)\n  a\\b";
        let names = [(0, 12, Go::People), (19, 10, Go::Branch("b_1".into()))];
        assert_eq!(
            plain(&marked(text, &names, false)),
            "@saraa-agent, see [#fix-login] (now)\n\u{a0}\u{a0}a\\b"
        );
    }

    #[test]
    fn a_long_post_shows_its_first_lines() {
        let lines = |n: usize| (1..=n).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        assert_eq!(first_lines(&lines(12)), None);
        let short = first_lines(&lines(13)).expect("one line too many");
        assert!(short.ends_with("line 12…"), "{short}");
        let long = "word ".repeat(400);
        let short = first_lines(&long).expect("too many characters");
        assert!(short.ends_with("word…") && short.chars().count() <= CHARS + 1);
    }
}

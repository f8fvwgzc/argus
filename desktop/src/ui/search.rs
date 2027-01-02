//! ⌘K: one field that finds sessions, issues, reviews and projects by name, and a tab that asks
//! about the code ([`super::ask`]).
//!
//! The panel is a dialog of the main window. What is typed is never logged: titles are prompt
//! text.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, actions, div, px, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, Sizable as _, Size, WindowExt as _, h_flex, v_flex};

use super::ask::{AskView, OpenFolders};
use super::board::BoardData;
use super::overlay::Width;
use super::projects::data::ProjectData;
use super::projects::sessions::{client_icon, session_title};
use super::projects::style;
use super::reviewer::{ReviewData, verdict};
use super::{icons, parts, widgets};
use crate::state::{AppState, ConvKind, Place, ProjectPart, Section};
use crate::theme::{self, Palette};

actions!(argus_search, [SearchUp, SearchDown, SearchNextTab, SearchPreviousTab]);

/// Key context of the panel (bindings in `app.rs`).
pub const KEY_CONTEXT: &str = "ArgusSearch";

/// Distance from the top and height of the panel. It keeps its own place, near the top, and
/// takes the width of a large dialog.
const TOP: f32 = 72.;
const HEIGHT: f32 = 492.;
/// Height of a result.
const ROW: f32 = 60.;
/// Results listed per tab.
const MOST: usize = 100;

/// What is searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Sessions,
    Issues,
    Reviews,
    Projects,
    /// Nothing is searched: the question is answered.
    Ask,
}

impl Tab {
    const ALL: [Tab; 5] = [Self::Sessions, Self::Issues, Self::Reviews, Self::Projects, Self::Ask];

    fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Sessions",
            Self::Issues => "Issues",
            Self::Reviews => "Reviews",
            Self::Projects => "Projects",
            Self::Ask => "Ask the code",
        }
    }

    /// What the empty field says.
    fn hint(self) -> &'static str {
        match self {
            Self::Ask => "Ask a question about the code",
            _ => "Search sessions, issues, reviews and projects",
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Sessions => "Scope: titles of every Codex session",
            Self::Issues => "Scope: issues of every project",
            Self::Reviews => "Scope: every code review",
            Self::Projects => "Scope: every project",
            Self::Ask => "Scope: the code of one folder",
        }
    }

    /// The tab that fits the page the panel is opened on.
    fn of(place: &Place) -> Self {
        if place.is_board() {
            Self::Issues
        } else if place.is_reviews() {
            Self::Reviews
        } else {
            Self::Sessions
        }
    }

    fn step(self, by: usize) -> Self {
        let at = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(at + by) % Self::ALL.len()]
    }
}

/// Where a result leads.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// Its project, where the answer names it, and the session.
    Session(Option<SharedString>, SharedString),
    /// Its project and the issue.
    Issue(SharedString, SharedString),
    /// Its project and the review.
    Review(SharedString, SharedString),
    Project(SharedString),
}

/// One result.
#[derive(Clone)]
struct Hit {
    target: Target,
    icon: Icon,
    title: SharedString,
    place: SharedString,
    at: i64,
    detail: SharedString,
}

/// Opens the panel, or closes it.
pub fn open(cx: &mut App) {
    crate::app::toggle_search(cx);
}

/// The panel.
pub struct SearchPanel {
    state: Entity<AppState>,
    projects: Entity<ProjectData>,
    board: Entity<BoardData>,
    reviews: Entity<ReviewData>,
    input: Entity<InputState>,
    ask: Entity<AskView>,
    tab: Tab,
    /// The results per tab, in the order of [`Tab::ALL`]; none for questions.
    hits: [Vec<Hit>; 5],
    selected: usize,
    scroll: UniformListScrollHandle,
    open: bool,
    _subscriptions: Vec<Subscription>,
}

impl SearchPanel {
    pub fn new(
        state: Entity<AppState>,
        projects: Entity<ProjectData>,
        board: Entity<BoardData>,
        reviews: Entity<ReviewData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(Tab::Sessions.hint()));
        let ask = cx.new(|cx| AskView::new(state.clone(), input.clone(), cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let typed = input.read(cx).value();
                        this.ask.update(cx, |ask, cx| ask.typed(&typed, cx));
                        this.selected = 0;
                        this.find(cx);
                    }
                    InputEvent::PressEnter { .. } if this.tab == Tab::Ask => {
                        this.ask.update(cx, |ask, cx| ask.enter(window, cx));
                    }
                    InputEvent::PressEnter { .. } => this.choose(this.selected, window, cx),
                    _ => {}
                },
            ),
            // The folder and the dots of the tab stand in the panel's own row.
            cx.observe(&ask, |_, _, cx| cx.notify()),
            cx.subscribe_in(&ask, window, |this, _, _: &OpenFolders, window, cx| {
                window.close_dialog(cx);
                this.closed(cx);
                this.state
                    .update(cx, |s, cx| s.go(|place| place.section = Section::Folders, cx));
            }),
            cx.observe(&projects, |this, _, cx| this.news(cx)),
            cx.observe(&board, |this, _, cx| this.news(cx)),
            cx.observe(&reviews, |this, _, cx| this.news(cx)),
        ];
        Self {
            state,
            projects,
            board,
            reviews,
            input,
            ask,
            tab: Tab::Sessions,
            hits: Default::default(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            open: false,
            _subscriptions: subscriptions,
        }
    }

    /// Opens the panel over the main window, or closes it.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        self.open = true;
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        self.ask.update(cx, |ask, cx| ask.start(cx));
        self.set_tab(Tab::of(&self.state.read(cx).place), window, cx);
        self.projects.update(cx, |d, cx| d.set_searching(true, cx));
        self.board.update(cx, |d, cx| d.reload(cx));
        self.reviews.update(cx, |d, cx| d.reload(cx));
        self.find(cx);
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, window, _| {
            let height = px(HEIGHT).min(window.viewport_size().height - px(TOP + 48.));
            let closed = panel.clone();
            dialog
                .w(Width::Large.px())
                .margin_top(px(TOP))
                .px(theme::XL)
                .py(theme::LG)
                .close_button(false)
                .on_close(move |_, _, cx| closed.update(cx, |this, cx| this.closed(cx)))
                .child(div().h(height).child(panel.clone()))
        });
        let focus = self.input.read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn closed(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.projects.update(cx, |d, cx| d.set_searching(false, cx));
    }

    fn news(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.find(cx);
        }
    }

    /// Looks for what is typed in every tab.
    fn find(&mut self, cx: &mut Context<Self>) {
        let words = words(&self.input.read(cx).value());
        self.hits = [
            self.sessions(&words, cx),
            self.issues(&words, cx),
            self.reviews(&words, cx),
            self.projects(&words, cx),
            Vec::new(),
        ];
        self.selected = self.selected.min(self.found().len().saturating_sub(1));
        cx.notify();
    }

    fn sessions(&self, words: &[String], cx: &App) -> Vec<Hit> {
        let data = self.projects.read(cx);
        let sessions = data.all.value.iter().flat_map(|all| &all.sessions);
        sessions
            .filter(|s| !s.background && matches(words, &[&s.title, &s.project, s.branch.as_deref().unwrap_or("")]))
            .take(MOST)
            .map(|s| Hit {
                target: Target::Session(
                    (!s.project_id.is_empty()).then(|| s.project_id.clone().into()),
                    s.id.clone().into(),
                ),
                icon: client_icon(&s.client),
                title: session_title(&s.title),
                place: s.project.clone().into(),
                at: s.updated_at,
                detail: [s.branch.as_deref().unwrap_or(""), &style::tilde(&s.cwd)]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
                    .into(),
            })
            .collect()
    }

    fn issues(&self, words: &[String], cx: &App) -> Vec<Hit> {
        let state = self.state.read(cx);
        let issues = self.board.read(cx).issues().iter();
        issues
            .filter(|i| matches(words, &[&i.title, &i.body, &format!("#{}", i.number)]))
            .take(MOST)
            .map(|i| Hit {
                target: Target::Issue(i.project_id.clone().into(), i.id.clone().into()),
                icon: icons::kanban(),
                title: format!("#{} {}", i.number, i.title).into(),
                place: state
                    .project(&i.project_id)
                    .map_or_else(SharedString::default, |p| p.name.clone().into()),
                at: i.updated_at,
                detail: one_line(&i.body),
            })
            .collect()
    }

    fn reviews(&self, words: &[String], cx: &App) -> Vec<Hit> {
        let p = theme::palette(cx);
        let reviews = self.reviews.read(cx).reviews().iter();
        reviews
            .filter(|r| matches(words, &[&r.title, &r.project, &r.summary]))
            .take(MOST)
            .map(|r| Hit {
                target: Target::Review(r.project_id.clone().into(), r.id.clone().into()),
                icon: icons::pull_request(),
                title: r.title.clone().into(),
                place: r.project.clone().into(),
                at: r.updated_at,
                detail: match &r.verdict {
                    Some(word) => format!("{} · {}", verdict(word, &p).0, one_line(&r.summary)).into(),
                    None => r.target.label().into(),
                },
            })
            .collect()
    }

    fn projects(&self, words: &[String], cx: &App) -> Vec<Hit> {
        let projects = self.state.read(cx).projects_sorted();
        projects
            .into_iter()
            .filter(|p| matches(words, &[&p.name, &p.root]))
            .take(MOST)
            .map(|p| Hit {
                target: Target::Project(p.id.clone().into()),
                icon: icons::folder(),
                title: p.name.clone().into(),
                place: widgets::counted(p.sessions, "session").into(),
                at: p.last_activity,
                detail: style::tilde(&p.root).into(),
            })
            .collect()
    }

    fn found(&self) -> &[Hit] {
        let at = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
        &self.hits[at]
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.tab == Tab::Ask {
            return self.ask.update(cx, |ask, cx| ask.step(down, cx));
        }
        let n = self.found().len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected + if down { 1 } else { n - 1 }) % n;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.selected = 0;
        self.input
            .update(cx, |input, cx| input.set_placeholder(tab.hint(), window, cx));
        if tab == Tab::Ask {
            self.ask.update(cx, |ask, cx| ask.shown(cx));
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Goes to a result and closes the panel.
    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.found().get(ix).map(|h| h.target.clone()) else {
            return;
        };
        window.close_dialog(cx);
        self.closed(cx);
        self.state.update(cx, |s, cx| {
            // The chosen project stays when the result is its own; else the result's project
            // takes its place, so the list beside the result has it ([`Place::hold`]).
            let home = s.home_of(match &target {
                Target::Project(id) => Some(id),
                Target::Session(project, _) => project.as_deref(),
                Target::Issue(project, _) | Target::Review(project, _) => Some(project),
            });
            match target {
                Target::Project(id) => s.select_project(id, cx),
                Target::Session(_, id) => s.go(
                    |place| {
                        place.show_conversations(ConvKind::Sessions);
                        place.hold(&home);
                        place.session = Some(id);
                    },
                    cx,
                ),
                Target::Issue(_, id) => s.go(
                    |place| {
                        place.show_part(ProjectPart::Board);
                        place.hold(&home);
                        place.issue = Some(id);
                    },
                    cx,
                ),
                Target::Review(_, id) => s.go(
                    |place| {
                        place.show_part(ProjectPart::Reviews);
                        place.hold(&home);
                        place.review = Some(id);
                    },
                    cx,
                ),
            }
        });
    }

    fn row(&self, ix: usize, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let Some(hit) = self.found().get(ix).cloned() else {
            return div().into_any_element();
        };
        let when = match (hit.place.is_empty(), hit.at > 0) {
            (_, false) => hit.place.clone(),
            (true, true) => widgets::when_short(hit.at, widgets::unix_now()).into(),
            (false, true) => format!("{} · {}", hit.place, widgets::when_short(hit.at, widgets::unix_now())).into(),
        };
        let (selected, hover) = (ix == self.selected, p.list_hover);
        v_flex()
            .id(("search-hit", ix))
            .w_full()
            .h(px(ROW))
            .justify_center()
            .px(theme::XL)
            .gap(theme::ICON_GAP)
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .text_size(theme::CAPTION)
            .when(selected, |s| s.bg(p.list_active))
            .when(!selected, |s| s.hover(move |s| s.bg(hover)))
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::ICON_GAP)
                    .child(hit.icon.size(px(15.)).flex_none().text_color(p.dim))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .child(hit.title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(when),
                    ),
            )
            .child(div().w_full().truncate().text_color(p.dim).child(hit.detail))
            .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
            .into_any_element()
    }

    fn nothing(&self, p: &Palette, cx: &App) -> AnyElement {
        let typed = self.input.read(cx).value();
        let loading = self.tab == Tab::Sessions && self.projects.read(cx).all.value.is_none();
        let elsewhere = self.hits.iter().any(|hits| !hits.is_empty());
        let (title, text): (SharedString, &str) = if loading {
            ("Loading the sessions…".into(), "")
        } else if typed.trim().is_empty() {
            (format!("No {} yet", self.tab.label().to_lowercase()).into(), "")
        } else {
            (
                format!("Nothing found for “{}”", typed.trim()).into(),
                if elsewhere {
                    "Other tabs have results. Press Tab to switch."
                } else {
                    "Try fewer or shorter words."
                },
            )
        };
        h_flex()
            .size_full()
            .child(parts::placeholder(icons::inbox(), title, text, None, p))
            .into_any_element()
    }
}

/// The words that are looked for, in lower case.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split_whitespace().map(str::to_string).collect()
}

/// Whether every word stands in one of the texts.
fn matches(words: &[String], texts: &[&str]) -> bool {
    words.is_empty() || {
        let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
        words.iter().all(|word| texts.iter().any(|t| t.contains(word)))
    }
}

/// The start of a longer text on one line.
fn one_line(text: &str) -> SharedString {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(240).collect::<String>().into()
}

impl Render for SearchPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let typed = !self.input.read(cx).value().is_empty();
        let tabs = Tab::ALL
            .iter()
            .zip(&self.hits)
            .map(|(tab, hits)| (tab.label().into(), (*tab != Tab::Ask).then_some(hits.len() as i64)))
            .collect();
        let at = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
        let view = cx.entity();
        let n = self.found().len();
        let asks = self.tab == Tab::Ask;
        let folder = asks
            .then(|| self.ask.update(cx, |ask, cx| ask.folder_button(&p, cx)))
            .flatten();
        let results = if asks {
            self.ask.clone().into_any_element()
        } else if n == 0 {
            self.nothing(&p, cx)
        } else {
            uniform_list(
                "search-results",
                n,
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    let p = theme::palette(cx);
                    range.map(|ix| this.row(ix, &p, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        let key = |keys: &'static str, what: &'static str| {
            h_flex()
                .gap(theme::XS)
                .child(
                    div()
                        .px(px(5.))
                        .rounded(px(5.))
                        .bg(p.muted)
                        .text_color(p.dim)
                        .child(keys),
                )
                .child(what)
        };
        let clear = self.input.clone();
        v_flex()
            .key_context(KEY_CONTEXT)
            .size_full()
            .gap(theme::MD)
            .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SearchNextTab, window, cx| this.set_tab(this.tab.step(1), window, cx)))
            .on_action(cx.listener(|this, _: &SearchPreviousTab, window, cx| {
                this.set_tab(this.tab.step(Tab::ALL.len() - 1), window, cx);
            }))
            .child(
                v_flex()
                    .flex_none()
                    .px(theme::SM)
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(
                        Input::new(&self.input)
                            .with_size(Size::Large)
                            .appearance(false)
                            .bordered(false)
                            .prefix(icons::search().size(px(16.)).text_color(p.dim))
                            .when(typed, |input| {
                                input.suffix(parts::row_button("search-clear", icons::close(), "Clear").on_click(
                                    move |_, window, cx| {
                                        clear.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                            input.focus(window, cx);
                                        });
                                    },
                                ))
                            }),
                    )
                    .child(
                        h_flex()
                            .px(theme::MD)
                            .justify_between()
                            .child(parts::text_tabs("search-tabs", tabs, at, &p, move |ix, window, cx| {
                                view.update(cx, |this, cx| this.set_tab(Tab::ALL[ix], window, cx));
                            }))
                            .children(folder),
                    ),
            )
            .child(div().flex_1().min_h_0().child(results))
            .child(
                h_flex()
                    .flex_none()
                    .px(theme::XL)
                    .gap(theme::LG)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(div().flex_1().min_w_0().truncate().child(self.tab.scope()))
                    .child(key("↑↓", "choose"))
                    .child(key("↵", if asks { "ask" } else { "open" }))
                    .child(key("esc", "close")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_to_stand_somewhere() {
        let typed = words("  Flaky SHOP ");
        assert_eq!(typed, ["flaky", "shop"]);
        assert!(matches(&typed, &["Fix the flaky test", "shop"]));
        assert!(!matches(&typed, &["Fix the flaky test", "web"]));
        assert!(matches(&[], &[""]), "nothing typed lists everything");
    }

    #[test]
    fn tabs_go_round() {
        assert_eq!(Tab::Projects.step(1), Tab::Ask);
        assert_eq!(Tab::Ask.step(1), Tab::Sessions);
        assert_eq!(Tab::Sessions.step(Tab::ALL.len() - 1), Tab::Ask);
    }

    #[test]
    fn the_panel_opens_on_the_tab_of_the_page() {
        let at = |change: &dyn Fn(&mut Place)| {
            let mut place = Place::default();
            change(&mut place);
            Tab::of(&place)
        };
        assert_eq!(at(&|_| {}), Tab::Issues, "the board");
        assert_eq!(at(&|p| p.issue = Some("i".into())), Tab::Issues);
        assert_eq!(at(&|p| p.show_part(ProjectPart::Reviews)), Tab::Reviews);
        for kind in ConvKind::ALL {
            assert_eq!(at(&|p| p.show_conversations(kind)), Tab::Sessions);
        }
        // Under another icon the part that was shown last is not the page.
        assert_eq!(at(&|p| p.section = Section::Rules), Tab::Sessions);
        assert_eq!(at(&|p| p.show_repo(crate::state::RepoTab::Changes)), Tab::Sessions);
    }

    #[test]
    fn a_body_is_shown_on_one_line() {
        assert_eq!(one_line("a\n\n  b\tc"), "a b c");
        assert_eq!(one_line(&"ü".repeat(400)).chars().count(), 240);
    }
}

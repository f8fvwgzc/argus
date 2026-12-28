//! The board: a head (its name once, how many issues are open, "Statuses" and "New issue"), a row
//! of filters, and the columns. The contexts come first, then the statuses of the project's
//! board, or the six kinds for all projects together. A column is a flat pale box with a light
//! line around it: a head with a line of its own (a dot, its name, its count in a box that has
//! the soft tint of its colour), its cards, and "New issue" at its foot as a link, which adds one
//! right there. A column is as high as its cards; a card is dragged to another column or to
//! another place in its own.
//!
//! - `card.rs`: what a card says and how it looks.
//! - `filter.rs`: what the row of filters hides.
//! - `statuses.rs`: the page the statuses are set on (Settings > Board), which "Statuses" opens.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::BoardData;
use super::card::{self, Look};
use super::context;
use super::data::cards;
use super::filter::{self, Fact, Filter};
use crate::api::board::{BoardContext, Column, Issue};
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette, StatusColor, StatusTone};
use crate::ui::{icons, parts, rules, widgets};

/// Narrowest column: five of them show in the window as it first opens, and three and a half in
/// the smallest one. A wider window shares its room between them; a narrower one scrolls sideways.
const COLUMN_MIN: f32 = 188.;
/// Widest column: a board of two statuses does not stretch over a wide window.
const COLUMN_MAX: f32 = 320.;
/// Between two columns.
const GAP: f32 = 12.;
/// Inside a column, around its cards.
const PADDING: f32 = 12.;
/// Between two cards of a column.
const CARD_GAP: f32 = 10.;
/// Cards drawn in a column before "Show more".
const CARDS: usize = 60;
/// The row with the board's name, and the row of filters under it.
const HEAD: f32 = 56.;
const FILTERS: f32 = 40.;
/// The width of the field that filters by words.
const SEARCH: f32 = 180.;
/// The head of a column, which ends on a line, and its foot.
const COLUMN_HEAD: f32 = 44.;
const COLUMN_FOOT: f32 = 40.;
/// The box with the count of a column.
const COUNT: f32 = 20.;

/// Width of a column when the page has `room` px for `columns` of them (the contexts count as
/// one): they share the room, each between [`COLUMN_MIN`] and [`COLUMN_MAX`].
fn column_width(room: f32, columns: usize) -> Pixels {
    let columns = columns.max(1) as f32;
    let gaps = GAP * (columns - 1.);
    px(((room - gaps) / columns).floor().clamp(COLUMN_MIN, COLUMN_MAX))
}

/// How many of `columns` columns are seen in `room` px without scrolling; the last one may be
/// seen in part.
#[cfg(test)]
fn columns_seen(room: f32, columns: usize) -> f32 {
    let width = f32::from(column_width(room, columns));
    ((room + GAP) / (width + GAP)).min(columns as f32)
}

/// Height the cards of a column may take in a window `window` px high, before they scroll: what
/// the strip, the head, the filters, the column's own head and foot and the page's lower margin
/// leave.
fn cards_room(window: f32, foot: bool) -> Pixels {
    let around = f32::from(theme::TITLEBAR) + HEAD + FILTERS + COLUMN_HEAD + f32::from(parts::PAGE_INSET) + 2.;
    let foot = if foot { COLUMN_FOOT } else { f32::from(theme::SM) };
    px((window - around - foot).max(96.))
}

/// The column a new issue goes to when no column was named: the first one for what is not
/// planned yet, else the first.
fn first_for_new(columns: &[Column]) -> usize {
    columns.iter().position(|c| c.kind == "backlog").unwrap_or(0)
}

/// Where a dropped card goes.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// Into this column of its project's board, by the column's id; the kind goes with it.
    Column(String),
    /// Among the issues of this kind: the board of all projects, where a column of one project
    /// means nothing, and a board whose own columns the engine has not told yet.
    Kind(String),
}

/// What a drop into `column` sends. `own`: the board is one project's and its columns are known.
fn target(column: &Column, own: bool) -> Target {
    if own {
        Target::Column(column.id.clone())
    } else {
        Target::Kind(column.kind.clone())
    }
}

/// Which column gets the field for a new title.
#[derive(Debug, Clone, PartialEq)]
enum Adding {
    /// The first one for new issues: asked for from the head, where no column is named.
    First,
    /// The column with this id: asked for at its foot.
    Column(String),
}

impl Adding {
    fn at(&self, columns: &[Column]) -> Option<usize> {
        match self {
            Adding::First => Some(first_for_new(columns)),
            Adding::Column(id) => columns.iter().position(|c| c.id == *id),
        }
    }
}

/// A card on its way to another place.
#[derive(Clone)]
struct DraggedIssue {
    id: SharedString,
    title: SharedString,
    width: Pixels,
}

impl Render for DraggedIssue {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        div()
            .w(self.width)
            .p(theme::MD)
            .rounded(theme::RADIUS_BOARD_CARD)
            .bg(p.surface)
            .border_1()
            .border_color(p.accent)
            .shadow_md()
            .text_size(theme::MESSAGE)
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.ink)
            .line_clamp(2)
            .text_ellipsis()
            .child(self.title.clone())
    }
}

/// What every column of one drawing of the board shares.
struct Shown {
    project: Option<SharedString>,
    columns: Arc<Vec<Column>>,
    /// A drop names a column of the project's own.
    own: bool,
    /// The service the board is narrowed to.
    service: Option<String>,
    width: Pixels,
    window: f32,
}

/// The board of one project, or of all.
pub struct ColumnsView {
    state: Entity<AppState>,
    data: Entity<BoardData>,
    /// The title of a new issue, and the column it goes to.
    new_title: Entity<InputState>,
    adding: Option<Adding>,
    /// How many cards a column shows, when "Show more" was clicked, by the column's id.
    more: HashMap<String, usize>,
    /// The words of the filter, and the rest of it. Kept while the app runs; never saved.
    search: Entity<InputState>,
    filter: Filter,
    _subscriptions: Vec<Subscription>,
}

impl ColumnsView {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_title = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter issues"));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &new_title,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.create(window, cx),
                    InputEvent::Blur if this.title(cx).is_empty() => this.cancel(cx),
                    _ => {}
                },
            ),
            cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter.text = search.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        Self {
            state,
            data,
            new_title,
            adding: None,
            more: Default::default(),
            search,
            filter: Filter::default(),
            _subscriptions: subscriptions,
        }
    }

    fn title(&self, cx: &Context<Self>) -> String {
        self.new_title.read(cx).value().trim().to_string()
    }

    fn project(&self, cx: &Context<Self>) -> Option<SharedString> {
        self.state.read(cx).chosen_project().cloned()
    }

    /// The service the board is narrowed to: only one project's board has one.
    fn service(&self, cx: &Context<Self>) -> Option<String> {
        let state = self.state.read(cx);
        state.chosen_project().and(state.place.service.clone())
    }

    fn add(&mut self, to: Adding, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = Some(to);
        self.new_title.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// "New issue" on the board of all projects: the board of the project that was picked, with
    /// the field for the title in its first column.
    fn add_in(&mut self, project: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.choose_project(Some(project), cx));
        self.add(Adding::First, window, cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            cx.notify();
        }
    }

    /// Enter: the issue is created and the field stays for the next one. It goes into the column
    /// the field stands in, and is about the service the board is narrowed to.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(adding), Some(project)) = (self.adding.clone(), self.project(cx)) else {
            return;
        };
        let title = self.title(cx);
        if title.is_empty() {
            return self.cancel(cx);
        }
        let service = self.service(cx);
        let (columns, known) = {
            let data = self.data.read(cx);
            (data.columns(Some(&project)), data.columns_known(&project))
        };
        let Some(column) = adding.at(&columns).map(|at| columns[at].clone()) else {
            return self.cancel(cx);
        };
        self.data.update(cx, |data, cx| match known {
            true => data.create_issue_in(&project, title, &column, service.as_deref(), false, cx),
            // The engine has not told the columns yet: the kind is always right.
            false => data.create_issue(&project, title, &column.kind, service.as_deref(), false, cx),
        });
        self.new_title.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn dropped(&mut self, dragged: &DraggedIssue, target: &Target, before: Option<&str>, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| match target {
            Target::Column(column) => data.move_to_column(&dragged.id, column, before, cx),
            Target::Kind(kind) => data.move_to_kind(&dragged.id, kind, before, cx),
        });
    }

    /// Takes every filter away, the service too.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = Filter::default();
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        if self.state.read(cx).place.service.is_some() {
            self.state.update(cx, |s, cx| s.set_service(None, cx));
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- head and filters

    /// The row under the strip: the name of the board once, the open issues, the two buttons.
    fn head(&self, project: Option<&SharedString>, open: Option<usize>, p: &Palette, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let name: SharedString = match project {
            Some(id) => state
                .project(id)
                .map_or_else(|| "Board".into(), |p| p.name.clone().into()),
            None => "All projects".into(),
        };
        let mut count = open.map(|open| widgets::counted(open, "open issue"));
        if project.is_none()
            && let Some(count) = &mut count
        {
            count.push_str(" · choose a project to add contexts");
        }
        let statuses = project.is_some().then(|| {
            let state = self.state.clone();
            parts::head_button("board-statuses")
                .label("Statuses")
                .icon(parts::head_icon(icons::sliders()))
                .tooltip("Set the statuses of this board")
                .on_click(move |_, _, cx| {
                    // Settings is a place of this window; the page there shows the chosen project.
                    state.update(cx, |s, cx| {
                        s.go(|place| place.show_settings(Some(SettingsPage::Board)), cx)
                    });
                })
        });
        let add = parts::head_button("board-add")
            .label("New issue")
            .icon(parts::head_icon(icons::plus()))
            .primary();
        let add = match project {
            Some(_) => add
                .on_click(cx.listener(|this, _, window, cx| this.add(Adding::First, window, cx)))
                .into_any_element(),
            // All projects together: an issue belongs to one of them.
            None => {
                let projects: Vec<(SharedString, SharedString)> = state
                    .projects_sorted()
                    .into_iter()
                    .filter(|project| !project.missing)
                    .map(|project| (project.id.clone().into(), project.name.clone().into()))
                    .collect();
                let view = cx.entity();
                add.dropdown_menu(move |menu, _, _| {
                    projects
                        .iter()
                        .fold(menu.label(menu_head(projects.len())), |menu, (id, name)| {
                            let (view, id) = (view.clone(), id.clone());
                            menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                                let id = id.clone();
                                view.update(cx, |this, cx| this.add_in(id, window, cx));
                            }))
                        })
                })
                .into_any_element()
            }
        };
        h_flex()
            .w_full()
            .flex_none()
            .h(px(HEAD))
            .px(parts::PAGE_INSET)
            .gap(theme::SM)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(theme::MD)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child(name),
                    )
                    .children(count.map(|count| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(count)
                    })),
            )
            .children(statuses)
            .child(add)
    }

    /// The row of filters, and at its end how many of the cards in the columns they show
    /// (`showing`: shown and all; `None` while there are no columns to count in).
    fn filters(
        &self,
        project: Option<&SharedString>,
        service: Option<&str>,
        showing: Option<(usize, usize)>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.state.read(cx);
        let services = project
            .and_then(|id| state.project(id))
            .map(|project| project.services.clone())
            .unwrap_or_default();
        let picker = (!services.is_empty() || service.is_some()).then(|| {
            let chosen = service.map(|path| {
                let named = services.iter().find(|s| s.path == path);
                named.map_or(path, |s| s.name.as_str()).to_string()
            });
            let label = chosen.map_or_else(|| "Service".to_string(), |name| format!("Service: {name}"));
            let (state, at) = (self.state.clone(), service.map(str::to_string));
            Button::new("board-service")
                .label(label)
                .dropdown_caret(true)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .when(service.is_none(), |button| button.ghost())
                .dropdown_menu(move |menu, _, _| {
                    let all = {
                        let state = state.clone();
                        PopupMenuItem::new("All services")
                            .checked(at.is_none())
                            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.set_service(None, cx)))
                    };
                    services.iter().fold(menu.item(all).separator(), |menu, service| {
                        let (state, path) = (state.clone(), service.path.clone());
                        menu.item(
                            PopupMenuItem::new(service.name.clone())
                                .checked(at.as_deref() == Some(service.path.as_str()))
                                .on_click(move |_, _, cx| {
                                    let path = path.clone();
                                    state.update(cx, |s, cx| s.set_service(Some(path), cx));
                                }),
                        )
                    })
                })
                .into_any_element()
        });
        let facts = Fact::ALL.map(|fact| {
            chip(("board-filter", fact as usize), fact.label(), self.filter.is(fact), p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.filter.toggle(fact);
                    cx.notify();
                },
            ))
        });
        let on = self.filter.is_on(service);
        let accent = p.accent;
        h_flex()
            .w_full()
            .flex_none()
            .h(px(FILTERS))
            .pb(theme::LG)
            .px(parts::PAGE_INSET)
            .gap(theme::SM)
            .child(
                // A fixed width: the filters beside it do not move when the line at the right
                // comes and goes, so a second click hits the filter that was clicked.
                div().flex_none().w(px(SEARCH)).child(
                    Input::new(&self.search)
                        .small()
                        .cleanable(true)
                        .prefix(icons::dense::search().size(px(12.)).text_color(p.dim)),
                ),
            )
            .children(picker)
            .children(facts)
            .child(div().flex_1().min_w_0())
            .when(on, |row| {
                row.children(showing.map(|showing| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(filter::showing_words(showing))
                }))
                .child(
                    div()
                        .id("board-filter-clear")
                        .flex_none()
                        .text_size(theme::LABEL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child("Clear")
                        .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                )
            })
    }

    // ---------------------------------------------------------------- columns

    /// The contexts of the project, or of all: what the model reads with the issues that link them.
    fn contexts(&self, shown: &Shown, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let project = shown.project.as_deref();
        let data = self.data.read(cx);
        let contexts: Vec<BoardContext> = data
            .contexts()
            .iter()
            .filter(|c| project.is_none_or(|id| c.project_id == id))
            .cloned()
            .collect();
        let count = contexts.len();
        let empty = contexts.is_empty();
        let cards = contexts.into_iter().map(|c| {
            let data = self.data.clone();
            let used = self
                .data
                .read(cx)
                .issues()
                .iter()
                .filter(|i| i.contexts.contains(&c.id))
                .count();
            let mut facts: Vec<String> = c.branch.clone().filter(|b| !b.is_empty()).into_iter().collect();
            if used > 0 {
                facts.push(widgets::counted(used, "issue"));
            }
            let body = c
                .body
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or_default()
                .to_string();
            card::card_box(SharedString::from(format!("context-{}", c.id)), p)
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(c.title.clone()),
                )
                .when(!body.is_empty(), |s| {
                    s.child(
                        div()
                            .w_full()
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(body),
                    )
                })
                .when(!facts.is_empty(), |s| s.child(caption(facts.join(" · "), p)))
                .on_click(move |_, window, cx| context::open(&data, &c.project_id, Some(&c), window, cx))
                .into_any_element()
        });
        let mut cards: Vec<AnyElement> = cards.collect();
        if empty {
            cards.push(
                div()
                    .px(theme::XS)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child("Requirements, decisions and transcripts. Link them to issues and the model reads them.")
                    .into_any_element(),
            );
        }
        let foot = project.map(|project| {
            let (project, data) = (project.to_string(), self.data.clone());
            foot("add-context", "New context", p)
                .on_click(move |_, window, cx| context::open(&data, &project, None, window, cx))
                .into_any_element()
        });
        let head = column_head(
            icons::dense::note().size(px(12.)).text_color(p.dim).into_any_element(),
            "Contexts",
            count,
            p.status_tone(StatusColor::Grey),
            p,
        );
        let room = cards_room(shown.window, foot.is_some());
        div()
            .id("column-contexts")
            .flex_none()
            .w(shown.width)
            .h_full()
            .child(
                column_box(p)
                    .child(head)
                    .children(card_list(cards, room, foot.is_some()))
                    .children(foot),
            )
            .into_any_element()
    }

    /// A column of issues: a status of the project's board, or a kind on the board of all.
    fn issues(&self, at: usize, shown: &Shown, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let column = &shown.columns[at];
        let project = shown.project.as_deref();
        let service = shown.service.as_deref();
        let issues: Vec<Issue> = cards(self.data.read(cx).issues(), &shown.columns, at, project)
            .into_iter()
            .filter(|issue| self.filter.shows(issue, service))
            .cloned()
            .collect();
        let count = issues.len();
        let most = self.more.get(&column.id).copied().unwrap_or(CARDS);
        let target = target(column, shown.own);
        let tone = p.status_tone_named(&column.color);
        let mut list: Vec<AnyElement> = issues
            .iter()
            .take(most)
            .map(|issue| self.card(issue, tone, &target, shown, p, cx))
            .collect();
        if count > most {
            let id = column.id.clone();
            list.push(
                Button::new(SharedString::from(format!("more-{at}")))
                    .label(format!("Show {} more", count - most))
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *this.more.entry(id.clone()).or_insert(CARDS) += CARDS * 4;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        // The foot: "New issue", or the field its title is typed in. Only one project's board
        // has it: an issue belongs to a project.
        let adding = self.adding.as_ref().and_then(|adding| adding.at(&shown.columns)) == Some(at);
        let foot = project.map(|_| {
            if adding {
                div()
                    .flex_none()
                    .mx(px(PADDING))
                    .mb(theme::SM)
                    .when(list.is_empty(), |s| s.mt(px(PADDING)))
                    .p(theme::XS)
                    .rounded(theme::RADIUS_BOARD_CARD)
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.accent)
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.cancel(cx);
                        }
                    }))
                    .child(Input::new(&self.new_title).appearance(false).small())
                    .into_any_element()
            } else {
                let to = Adding::Column(column.id.clone());
                foot(("add-issue", at), "New issue", p)
                    .on_click(cx.listener(move |this, _, window, cx| this.add(to.clone(), window, cx)))
                    .into_any_element()
            }
        });
        let head = column_head(
            card::status_dot(tone.dot).into_any_element(),
            column.name.clone(),
            count,
            tone,
            p,
        );
        let room = cards_room(shown.window, foot.is_some());
        let (group, over, soft) = (
            SharedString::from(format!("board-column-{at}")),
            p.accent,
            p.accent_soft,
        );
        // The whole height under a column takes a drop, so a short column is no small target.
        div()
            .id(("column", at))
            .group(group.clone())
            .flex_none()
            .w(shown.width)
            .h_full()
            .rounded(theme::RADIUS_COLUMN)
            .drag_over::<DraggedIssue>(move |s, _, _, _| s.bg(soft))
            .on_drop(cx.listener(move |this, dragged: &DraggedIssue, _, cx| {
                this.dropped(dragged, &target, None, cx);
            }))
            .child(
                column_box(p)
                    .group_drag_over::<DraggedIssue>(group, move |s| s.border_color(over))
                    .child(head)
                    .children(card_list(list, room, foot.is_some()))
                    .children(foot),
            )
            .into_any_element()
    }

    fn card(
        &self,
        issue: &Issue,
        tone: StatusTone,
        target: &Target,
        shown: &Shown,
        p: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id: SharedString = issue.id.clone().into();
        let dragged = DraggedIssue {
            id: id.clone(),
            title: issue.title.clone().into(),
            // As wide as the card it was: the column without its line and its padding.
            width: shown.width - px(2. * PADDING + 2.),
        };
        let look = {
            let project = self.state.read(cx).project(&issue.project_id);
            let after = self.data.read(cx).after(&issue.id).map(|after| after.as_ref());
            Look::of(issue, tone.dot, project, after, shown.project.is_none()).in_tone(tone)
        };
        let accent = p.accent;
        let (state, open_id, target) = (self.state.clone(), id.clone(), target.clone());
        card::issue_card(
            SharedString::from(format!("issue-{id}")),
            SharedString::from(format!("issue-bar-{id}")),
            look,
            p,
        )
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedIssue>(move |s, _, _, _| s.border_color(accent))
        .on_drop(cx.listener({
            let id = id.clone();
            move |this, dragged: &DraggedIssue, _, cx| {
                // In front of the card it was dropped on; the column under the card does not
                // get the drop as well.
                this.dropped(dragged, &target, Some(&id), cx);
            }
        }))
        .on_click(move |_, _, cx| {
            let id = open_id.clone();
            state.update(cx, |s, cx| s.go(|place| place.issue = Some(id), cx));
        })
        .into_any_element()
    }

    fn skeleton(&self, p: &Palette) -> AnyElement {
        h_flex()
            .size_full()
            .items_start()
            .gap(px(GAP))
            .px(parts::PAGE_INSET)
            .pb(parts::PAGE_INSET)
            .children((0..5).map(|i| {
                column_box(p)
                    .w(px(COLUMN_MIN))
                    .flex_none()
                    .gap(px(CARD_GAP))
                    .p(px(PADDING))
                    .child(Skeleton::new().w(px(90.)).h(px(12.)).my(theme::SM))
                    .children(
                        (0..(3 - i % 3)).map(|_| Skeleton::new().w_full().h(px(72.)).rounded(theme::RADIUS_BOARD_CARD)),
                    )
            }))
            .into_any_element()
    }
}

/// The visible box of a column: flat and pale, with a light line around it; as high as what is
/// in it, and no higher than the page.
fn column_box(p: &Palette) -> Div {
    v_flex()
        .w_full()
        .max_h_full()
        .rounded(theme::RADIUS_COLUMN)
        .border_1()
        .border_color(p.hairline)
        .bg(p.column)
}

/// The head of a column, which ends on a line of its own: a mark, its name, and how many cards
/// it has in a small box with the soft tint of the column's colour.
fn column_head(mark: AnyElement, name: impl Into<SharedString>, count: usize, tone: StatusTone, p: &Palette) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .h(px(COLUMN_HEAD))
        .px(px(PADDING))
        .gap(theme::SM)
        .border_b_1()
        .border_color(p.hairline)
        .child(mark)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(name.into()),
        )
        .child(
            h_flex()
                .flex_none()
                .min_w(px(COUNT))
                .h(px(COUNT))
                .px(px(5.))
                .justify_center()
                .rounded(theme::RADIUS_BADGE)
                .bg(tone.soft)
                .text_size(theme::LABEL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone.text)
                .font_features(theme::tabular())
                .child(widgets::n(count as i64)),
        )
}

/// The cards of a column, which scroll once they are higher than `room`. Nothing for none.
/// `foot`: a foot follows, which brings its own room under the last card.
fn card_list(cards: Vec<AnyElement>, room: Pixels, foot: bool) -> Option<AnyElement> {
    (!cards.is_empty()).then(|| {
        v_flex()
            .w_full()
            .max_h(room)
            .gap(px(CARD_GAP))
            .px(px(PADDING))
            .pt(px(PADDING))
            .pb(if foot { theme::SM } else { px(PADDING) })
            .children(cards)
            .overflow_y_scrollbar()
            .into_any_element()
    })
}

/// The foot of a column: a link in the accent, "+" and what it adds. It starts where the cards
/// over it do.
fn foot(id: impl Into<gpui::ElementId>, words: &'static str, p: &Palette) -> Stateful<Div> {
    let (soft, hover) = (p.accent_soft, p.accent_hover);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(COLUMN_FOOT - 8.))
        .mx(theme::XS)
        .my(theme::XS)
        .px(theme::SM)
        .gap(theme::ICON_GAP)
        .rounded(theme::RADIUS_ROW)
        .text_size(theme::CAPTION)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.accent)
        .cursor_pointer()
        .hover(move |s| s.bg(soft).text_color(hover))
        .child(icons::dense::plus().size(px(12.)))
        .child(words)
}

/// The first line of the menu of "New issue" on the board of all projects. With no project
/// there is nothing to pick: it says where one is made.
fn menu_head(projects: usize) -> &'static str {
    match projects {
        0 => "No project yet. Make one with New project in the sidebar.",
        _ => "In which project?",
    }
}

/// A filter that is on or off: a chip, in the one shape chips have. On, it is filled with the
/// soft accent and ticked.
fn chip(id: impl Into<gpui::ElementId>, label: &'static str, on: bool, p: &Palette) -> Stateful<Div> {
    let hover = p.fill;
    parts::chip_box()
        .id(id)
        .flex_none()
        .px(theme::SM)
        .gap(theme::XS)
        .border_1()
        .cursor_pointer()
        .when(on, |s| {
            s.bg(p.accent_soft)
                .border_color(p.accent)
                .text_color(p.accent)
                .child(icons::dense::check().size(px(11.)))
        })
        .when(!on, |s| {
            s.border_color(p.hairline).text_color(p.dim).hover(move |s| s.bg(hover))
        })
        .child(label)
}

fn caption(text: String, p: &Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text)
}

impl Render for ColumnsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let project = self.project(cx);
        let service = self.service(cx);
        let data = self.data.read(cx);
        let loaded = data.board.is_some();
        let own: Vec<&Issue> = data
            .issues()
            .iter()
            .filter(|i| project.as_deref().is_none_or(|id| i.project_id == id))
            .collect();
        let open = loaded.then(|| own.iter().filter(|i| i.is_open()).count());
        // The board of a project is drawn with the columns of that project: until the engine
        // has said which they are, the six kinds would show for a moment and then change.
        let waits = loaded && project.as_deref().is_some_and(|id| !data.columns_answered(id));
        // Counted over the cards the columns hold: the line and the columns say the same.
        let showing = (loaded && !waits).then(|| {
            let columns = data.columns(project.as_deref());
            let held = (0..columns.len()).flat_map(|at| cards(data.issues(), &columns, at, project.as_deref()));
            self.filter.shown_of(held, service.as_deref())
        });
        let body = if waits {
            self.skeleton(&p)
        } else if loaded {
            let columns = data.columns(project.as_deref());
            let shown = Shown {
                own: project.as_deref().is_some_and(|id| data.columns_known(id)),
                width: column_width(rules::content_width(window, cx), columns.len() + 1),
                window: window.viewport_size().height.as_f32(),
                project: project.clone(),
                service: service.clone(),
                columns,
            };
            let contexts = self.contexts(&shown, &p, cx);
            let columns: Vec<AnyElement> = (0..shown.columns.len())
                .map(|at| self.issues(at, &shown, &p, cx))
                .collect();
            // As wide as its columns: those that do not fit are scrolled to.
            h_flex()
                .size_full()
                .items_start()
                .gap(px(GAP))
                .px(parts::PAGE_INSET)
                .pb(parts::PAGE_INSET)
                .child(contexts)
                .children(columns)
                .overflow_x_scrollbar()
                .into_any_element()
        } else if let Some(error) = data.error.clone() {
            let retry = Button::new("board-retry")
                .label("Try again")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |d, cx| d.reload(cx))))
                .into_any_element();
            parts::empty_card(icons::kanban(), "The board did not load", error, Some(retry), &p)
        } else {
            self.skeleton(&p)
        };
        v_flex()
            .size_full()
            // The strip names the place; the head under it names the board, once.
            .child(parts::page_strip("Board", parts::PAGE_INSET, &p))
            .child(self.head(project.as_ref(), open, &p, cx))
            .child(self.filters(project.as_ref(), service.as_deref(), showing, &p, cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::{self, default_columns};

    #[test]
    fn the_menu_of_a_new_issue_says_when_there_is_no_project() {
        assert_eq!(menu_head(2), "In which project?");
        assert!(menu_head(0).starts_with("No project yet."));
        assert!(menu_head(0).contains("New project"));
    }

    fn column(id: &str, kind: &str) -> Column {
        Column {
            id: id.into(),
            name: id.to_uppercase(),
            kind: kind.into(),
            color: "grey".into(),
        }
    }

    /// The page of a window as wide as `window`, beside the rail and the sidebar.
    fn room(window: f32) -> f32 {
        theme::page_width(window)
    }

    #[test]
    fn five_columns_show_in_the_first_window_and_three_and_a_half_in_the_smallest() {
        // A board with five statuses of its own, and the six kinds: the contexts are one more.
        for columns in [6, 7] {
            let first = columns_seen(room(theme::WINDOW_DEFAULT.0), columns);
            assert!((5. ..6.).contains(&first), "{columns} columns: {first} are seen");
            let smallest = columns_seen(room(theme::WINDOW_MIN.0), columns);
            assert!(smallest >= 3.5, "{columns} columns: {smallest} are seen");
            assert_eq!(column_width(room(theme::WINDOW_DEFAULT.0), columns), px(COLUMN_MIN));
        }
        // Five whole ones, not four and a part.
        let whole = 5. * COLUMN_MIN + 4. * GAP;
        assert!(whole <= room(theme::WINDOW_DEFAULT.0));
    }

    #[test]
    fn the_columns_share_a_wide_window_up_to_a_widest_and_run_past_a_narrow_one() {
        assert_eq!(column_width(500., 7), px(COLUMN_MIN), "they scroll sideways");
        // A window of 1,800 px: six columns have room and share it.
        let wide = column_width(room(1800.), 6);
        assert!(wide > px(COLUMN_MIN) && wide < px(COLUMN_MAX));
        assert!(f32::from(wide) * 6. + GAP * 5. <= room(1800.));
        assert_eq!(columns_seen(room(1800.), 6), 6.);
        // Two columns do not stretch over it.
        assert_eq!(column_width(room(1800.), 2), px(COLUMN_MAX));
        assert_eq!(column_width(room(1800.), 0), px(COLUMN_MAX), "never divided by nothing");
    }

    #[test]
    fn the_cards_of_a_column_get_what_the_window_leaves() {
        let (with_foot, without) = (
            cards_room(theme::WINDOW_MIN.1, true),
            cards_room(theme::WINDOW_MIN.1, false),
        );
        assert!(with_foot < without);
        // The smallest window still shows three cards of a column and its foot.
        assert!(with_foot >= px(3. * 100.), "{with_foot:?}");
        // Head, cards and foot of a column end above the lower margin of the page.
        let column = COLUMN_HEAD + f32::from(with_foot) + COLUMN_FOOT + 2.;
        let page = theme::WINDOW_MIN.1 - f32::from(theme::TITLEBAR) - HEAD - FILTERS - f32::from(parts::PAGE_INSET);
        assert!(column <= page, "{column} in {page}");
        assert_eq!(cards_room(100., true), px(96.), "never nothing");
    }

    #[test]
    fn a_drop_on_a_projects_board_sends_the_column_and_on_all_projects_the_kind() {
        let review = Column {
            id: "b7d2a4183f9a1c0e".into(),
            name: "In review".into(),
            kind: "in_progress".into(),
            color: "violet".into(),
        };
        // One project, columns known: the column, and the engine gets the kind beside it.
        let own = target(&review, true);
        assert_eq!(own, Target::Column("b7d2a4183f9a1c0e".into()));
        assert_eq!(
            board::column_fields(&review),
            serde_json::json!({ "column": "b7d2a4183f9a1c0e", "status": "in_progress" })
        );
        // All projects, or columns not told yet: the kind alone, never a column's id.
        let all = target(&review, false);
        assert_eq!(all, Target::Kind("in_progress".into()));
        let Target::Kind(kind) = all else { unreachable!() };
        assert_eq!(
            board::kind_fields(&kind),
            serde_json::json!({ "status": "in_progress" })
        );
        // The six kinds of all projects: each column sends its kind.
        for (column, kind) in default_columns().iter().zip(board::KINDS) {
            assert_eq!(target(column, false), Target::Kind(kind.into()));
        }
    }

    #[test]
    fn a_new_issue_goes_to_the_column_that_was_asked_for() {
        let columns = [
            column("ready", "todo"),
            column("ideas", "backlog"),
            column("later", "backlog"),
            column("shipped", "done"),
        ];
        // From the head: the first column for what is not planned yet.
        assert_eq!(first_for_new(&columns), 1);
        assert_eq!(Adding::First.at(&columns), Some(1));
        // A board without such a column: its first one.
        assert_eq!(first_for_new(&columns[3..]), 0);
        assert_eq!(first_for_new(&default_columns()), 0);
        // From a foot: that column, as long as it is there.
        assert_eq!(Adding::Column("shipped".into()).at(&columns), Some(3));
        assert_eq!(Adding::Column("gone".into()).at(&columns), None);
    }
}

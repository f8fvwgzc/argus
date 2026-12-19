//! The columns: contexts first, then the issues by status. A card is dragged to another column or
//! to another place in its own; "+" adds one right there.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::BoardData;
use super::context;
use super::data::sorted;
use crate::api::board::{BoardContext, COLUMNS, Issue};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::projects::style;
use crate::ui::{icons, parts, rules, widgets};

/// Narrowest column. A wider window shares its room between them; a narrower one scrolls sideways.
const COLUMN_WIDTH: f32 = 255.;
/// Cards drawn in a column before "Show more".
const CARDS: usize = 60;

/// A card on its way to another place.
#[derive(Clone)]
struct DraggedIssue {
    id: SharedString,
    title: SharedString,
}

impl Render for DraggedIssue {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        div()
            .w(px(COLUMN_WIDTH - 24.))
            .p(theme::MD)
            .rounded(theme::RADIUS_ROW)
            .bg(p.surface)
            .border_1()
            .border_color(p.accent)
            .shadow_md()
            .text_size(theme::BODY)
            .text_color(p.ink)
            .line_clamp(2)
            .text_ellipsis()
            .child(self.title.clone())
    }
}

/// The board of one project, or of all.
pub struct ColumnsView {
    state: Entity<AppState>,
    data: Entity<BoardData>,
    /// The title of a new issue, and the column it goes to.
    new_title: Entity<InputState>,
    adding: Option<&'static str>,
    /// How many cards a column shows, when "Show more" was clicked.
    more: std::collections::HashMap<&'static str, usize>,
    _subscriptions: Vec<Subscription>,
}

impl ColumnsView {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_title = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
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
        ];
        Self {
            state,
            data,
            new_title,
            adding: None,
            more: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    fn title(&self, cx: &Context<Self>) -> String {
        self.new_title.read(cx).value().trim().to_string()
    }

    fn project(&self, cx: &Context<Self>) -> Option<SharedString> {
        self.state.read(cx).board_project().cloned()
    }

    fn add(&mut self, status: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = Some(status);
        self.new_title.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            cx.notify();
        }
    }

    /// Enter: the issue is created and the field stays for the next one.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(status), Some(project)) = (self.adding, self.project(cx)) else {
            return;
        };
        let title = self.title(cx);
        if title.is_empty() {
            return self.cancel(cx);
        }
        self.data
            .update(cx, |data, cx| data.create_issue(&project, title, status, false, cx));
        self.new_title.update(cx, |input, cx| input.set_value("", window, cx));
    }

    // ---------------------------------------------------------------- columns

    /// A column: a panel a little darker than the page, its name and number on top.
    fn column(
        &self,
        id: &'static str,
        name: &'static str,
        count: usize,
        add: Option<AnyElement>,
        width: Pixels,
        p: &Palette,
    ) -> gpui::Stateful<gpui::Div> {
        v_flex()
            .id(id)
            .flex_none()
            .w(width)
            .h_full()
            .rounded(theme::RADIUS_CARD)
            .bg(p.sidebar)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(40.))
                    .pl(theme::MD)
                    .pr(theme::SM)
                    .gap(theme::ICON_GAP)
                    .child(
                        div()
                            .text_size(theme::CAPTION)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(count.to_string()),
                    )
                    .children(add),
            )
    }

    /// The scrolling cards of a column.
    fn cards(children: Vec<AnyElement>) -> gpui::Div {
        div().flex_1().min_h_0().overflow_hidden().child(
            div()
                .size_full()
                .overflow_y_scrollbar()
                .child(v_flex().gap(theme::SM).px(theme::SM).pb(theme::SM).children(children)),
        )
    }

    fn contexts(&self, project: Option<&str>, width: Pixels, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let contexts: Vec<BoardContext> = data
            .contexts()
            .iter()
            .filter(|c| project.is_none_or(|id| c.project_id == id))
            .cloned()
            .collect();
        let count = contexts.len();
        let add = project.map(|project| {
            let (project, data) = (project.to_string(), self.data.clone());
            add_button(
                "add-context".into(),
                "New context: a requirement, a decision, a transcript".into(),
            )
            .on_click(move |_, window, cx| context::open(&data, &project, None, window, cx))
            .into_any_element()
        });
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
            card_box(SharedString::from(format!("context-{}", c.id)), p)
                .child(
                    h_flex()
                        .gap(theme::ICON_GAP)
                        .child(icons::note().size(px(13.)).flex_none().text_color(p.dim))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(c.title.clone()),
                        ),
                )
                .when(!body.is_empty(), |s| {
                    s.child(
                        div()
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
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child("Requirements, decisions and transcripts. Link them to issues and the model reads them.")
                    .into_any_element(),
            );
        }
        self.column("column-contexts", "Contexts", count, add, width, p)
            .child(Self::cards(cards))
            .into_any_element()
    }

    fn issues(
        &self,
        status: &'static str,
        name: &'static str,
        project: Option<&SharedString>,
        width: Pixels,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let data = self.data.read(cx);
        let issues: Vec<Issue> = sorted(data.issues(), status, project.map(|p| p.as_ref()))
            .into_iter()
            .cloned()
            .collect();
        let count = issues.len();
        let shown = self.more.get(status).copied().unwrap_or(CARDS);
        let add = project.map(|_| {
            add_button(format!("add-{status}").into(), format!("New issue in {name}").into())
                .on_click(cx.listener(move |this, _, window, cx| this.add(status, window, cx)))
                .into_any_element()
        });
        let field = (self.adding == Some(status) && project.is_some()).then(|| {
            div()
                .p(theme::XS)
                .rounded(theme::RADIUS_ROW)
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
        });
        let mut cards: Vec<AnyElement> = field.into_iter().collect();
        cards.extend(
            issues
                .iter()
                .take(shown)
                .map(|issue| self.card(issue, project.is_none(), p, cx)),
        );
        if count > shown {
            cards.push(
                Button::new(SharedString::from(format!("more-{status}")))
                    .label(format!("Show {} more", count - shown))
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *this.more.entry(status).or_insert(CARDS) += CARDS * 4;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let hover = p.list_active;
        self.column(status, name, count, add, width, p)
            .drag_over::<DraggedIssue>(move |s, _, _, _| s.bg(hover))
            .on_drop(cx.listener(move |this, dragged: &DraggedIssue, _, cx| {
                this.data
                    .update(cx, |data, cx| data.move_issue(&dragged.id, status, None, cx));
            }))
            .child(Self::cards(cards))
            .into_any_element()
    }

    fn card(&self, issue: &Issue, with_project: bool, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let id: SharedString = issue.id.clone().into();
        let dragged = DraggedIssue {
            id: id.clone(),
            title: issue.title.clone().into(),
        };
        let accent = p.accent;
        let mut facts = vec![format!("#{}", issue.number)];
        if with_project && let Some(project) = self.state.read(cx).project(&issue.project_id) {
            facts.push(project.name.clone());
        }
        if let Some(branch) = issue.branch.clone().filter(|b| !b.is_empty()) {
            facts.push(branch);
        }
        let quiet = matches!(issue.status.as_str(), "done" | "canceled");
        let state = self.state.clone();
        let open_id = id.clone();
        let status: SharedString = issue.status.clone().into();
        card_box(SharedString::from(format!("issue-{id}")), p)
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .drag_over::<DraggedIssue>(move |s, _, _, _| s.border_color(accent))
            .on_drop(cx.listener({
                let id = id.clone();
                move |this, dragged: &DraggedIssue, _, cx| {
                    let (id, status) = (id.clone(), status.clone());
                    this.data
                        .update(cx, |data, cx| data.move_issue(&dragged.id, &status, Some(&id), cx));
                }
            }))
            .on_click(move |_, _, cx| {
                let id = open_id.clone();
                state.update(cx, |s, cx| s.go(|place| place.issue = Some(id), cx));
            })
            .child(
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .font_weight(FontWeight::MEDIUM)
                    .when(quiet, |s| s.text_color(p.dim).font_weight(FontWeight::NORMAL))
                    .child(issue.title.clone()),
            )
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .when(issue.is_running(), |s| {
                        s.child(style::dot(
                            SharedString::from(format!("issue-dot-{id}")),
                            style::Live::Working,
                            style::DOT,
                            p,
                        ))
                    })
                    .when(issue.run.state == "failed", |s| {
                        s.child(div().flex_none().size(style::DOT).rounded_full().bg(p.bad))
                    })
                    .child(caption(
                        match issue.run.last.as_str() {
                            last if issue.is_running() && !last.is_empty() => format!("{} · {last}", facts[0]),
                            _ => facts.join(" · "),
                        },
                        p,
                    )),
            )
            .into_any_element()
    }

    fn skeleton(&self, p: &Palette) -> AnyElement {
        h_flex()
            .size_full()
            .items_start()
            .gap(theme::SM)
            .px(parts::PAGE_INSET)
            .pb(parts::PAGE_INSET)
            .children((0..5).map(|i| {
                v_flex()
                    .flex_1()
                    .h_full()
                    .gap(theme::SM)
                    .p(theme::SM)
                    .rounded(theme::RADIUS_CARD)
                    .bg(p.sidebar)
                    .child(Skeleton::new().w(px(90.)).h(px(12.)).my(theme::SM))
                    .children((0..(4 - i % 3)).map(|_| Skeleton::new().w_full().h(px(62.)).rounded(theme::RADIUS_ROW)))
            }))
            .into_any_element()
    }
}

/// Width of a column when the page has `room` px: the contexts and every status share it.
fn column_width(room: f32) -> Pixels {
    let columns = COLUMNS.len() as f32 + 1.;
    let gaps = f32::from(theme::SM) * (columns - 1.);
    px(((room - gaps) / columns).floor().max(COLUMN_WIDTH))
}

/// The "+" of a column.
fn add_button(id: SharedString, words: SharedString) -> Button {
    Button::new(id)
        .icon(icons::plus().size(px(13.)))
        .ghost()
        .small()
        .rounded(theme::RADIUS_BUTTON)
        .tooltip(words)
}

/// The box of a card.
fn card_box(id: SharedString, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let strong = p.line_strong;
    v_flex()
        .id(id)
        .flex_none()
        .gap(theme::ICON_GAP)
        .p(theme::MD)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .bg(p.surface)
        .text_size(theme::MESSAGE)
        .cursor_pointer()
        .hover(move |s| s.border_color(strong).shadow_sm())
}

fn caption(text: String, p: &Palette) -> gpui::Div {
    div()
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
        let state = self.state.read(cx);
        let name = match &project {
            Some(id) => state
                .project(id)
                .map_or_else(|| "Board".to_string(), |p| p.name.clone()),
            None => "All projects".into(),
        };
        let data = self.data.read(cx);
        let mut subtitle = Vec::new();
        if !data.board.is_none() {
            let open = data
                .issues()
                .iter()
                .filter(|i| project.as_deref().is_none_or(|id| i.project_id == id))
                .filter(|i| i.is_open())
                .count();
            subtitle.push(widgets::counted(open, "open issue"));
            if project.is_none() {
                subtitle.push("choose a project to add contexts and issues".into());
            }
        }
        let body = if !data.board.is_none() {
            let width = column_width(rules::content_width(window, cx));
            let contexts = self.contexts(project.as_deref(), width, &p, cx);
            let columns: Vec<AnyElement> = COLUMNS
                .iter()
                .map(|(status, name)| self.issues(status, name, project.as_ref(), width, &p, cx))
                .collect();
            // As wide as its columns: those that do not fit are scrolled to.
            h_flex()
                .size_full()
                .items_start()
                .gap(theme::SM)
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
        let add = project.is_some().then(|| {
            Button::new("board-add")
                .label("New issue")
                .icon(icons::plus().size(px(13.)))
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(cx.listener(|this, _, window, cx| this.add("backlog", window, cx)))
                .into_any_element()
        });
        v_flex()
            .size_full()
            .child(parts::page_header(
                name,
                subtitle.join(" · "),
                add.into_iter().collect(),
                parts::PAGE_INSET,
                &p,
            ))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_share_a_wide_window_and_run_past_a_narrow_one() {
        assert_eq!(column_width(700.), px(COLUMN_WIDTH));
        assert_eq!(column_width(1576.), px(COLUMN_WIDTH));
        let wide = column_width(2400.);
        assert!(wide > px(COLUMN_WIDTH));
        assert!(f32::from(wide) * 7. + f32::from(theme::SM) * 6. <= 2400.);
    }
}

//! The page of one issue: what it is on the left, the conversation about it on the right
//! (`conversation.rs`).
//!
//! Title, text and plan are edited in place and saved when the field loses focus. "Ask" and "Make
//! plan" are read-only, "Start work" lets the model edit files in the issue's own worktree.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextViewState;
use gpui_component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::{Value, json};

use super::{BoardData, context, place, talk::TalkView};
use crate::api::board::{COLUMNS, Issue};
use crate::state::{AppState, ProjectTab, Section};
use crate::theme::{self, Palette};
use crate::ui::chat::words;
use crate::ui::composer::{Drafts, Unsent};
use crate::ui::providers::ProviderData;
use crate::ui::{composer, icons, parts};

/// A field that is being edited and what it was when the edit began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Body,
    Plan,
}

/// The page of the open issue.
pub struct IssueView {
    pub(super) state: Entity<AppState>,
    pub(super) data: Entity<BoardData>,
    pub(super) providers: Entity<ProviderData>,
    /// The issue the fields belong to.
    shown: Option<SharedString>,
    pub(super) title: Entity<InputState>,
    body: Entity<TextareaState>,
    plan: Entity<TextareaState>,
    plan_text: Entity<TextViewState>,
    plan_shown: SharedString,
    editing_plan: bool,
    pub(super) message: Entity<TextareaState>,
    /// What was written to other issues.
    drafts: Drafts,
    pub(super) talk: Entity<TalkView>,
    _subscriptions: Vec<Subscription>,
}

impl IssueView {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<BoardData>,
        providers: Entity<ProviderData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 16)
                .placeholder("What should change, and how to check it")
        });
        let plan = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 24).placeholder("The plan"));
        let message = composer::input("Ask about this issue", window, cx);
        let talk = cx.new(|cx| TalkView::new(state.clone(), data.clone(), cx));
        let plan_text = cx.new(|cx| TextViewState::markdown("", cx));
        let saved = |field: Field| {
            move |this: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { secondary: true, .. }) {
                    this.save(field, cx);
                }
            }
        };
        let (save_title, save_body, save_plan) = (saved(Field::Title), saved(Field::Body), saved(Field::Plan));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&data, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe(&providers, |_, _, cx| cx.notify()),
            cx.subscribe_in(&data, window, |this, _, unsent: &Unsent, window, cx| {
                if this.shown == unsent.to {
                    unsent.give_back(&this.message, window, cx);
                } else if let Some(issue) = unsent.to.clone() {
                    this.drafts.keep(issue, &unsent.text);
                }
            }),
            cx.subscribe(&title, move |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save(Field::Title, cx);
                }
                save_title(this, event, cx);
            }),
            cx.subscribe(&body, move |this, _, event: &InputEvent, cx| save_body(this, event, cx)),
            cx.subscribe(&plan, move |this, _, event: &InputEvent, cx| save_plan(this, event, cx)),
            cx.subscribe_in(
                &message,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.send("discuss", window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        let mut view = Self {
            state,
            data,
            providers,
            shown: None,
            title,
            body,
            plan,
            plan_text,
            plan_shown: "".into(),
            editing_plan: false,
            message,
            drafts: Drafts::default(),
            talk,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    pub(super) fn issue<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Issue> {
        self.data.read(cx).issue(self.shown.as_ref()?)
    }

    /// Follows the open issue: another one fills the fields; news of the same one only the parts
    /// that are not being edited.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = &self.state.read(cx).place;
        let open = place.issue.clone().filter(|_| place.section == Section::Board);
        if open.is_some() && open != self.shown {
            self.leave(cx);
            let before = std::mem::replace(&mut self.shown, open.clone());
            self.editing_plan = false;
            self.drafts.switch(&self.message, (before, open.as_ref()), window, cx);
            self.fill(true, window, cx);
        } else if open.is_some() {
            self.fill(false, window, cx);
        }
        self.talk.update(cx, |talk, cx| talk.show(open, cx));
        cx.notify();
    }

    /// Puts the issue's texts into the fields; those with the focus only when `all`.
    fn fill(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let put = |text: &str, focused: bool, now: SharedString| (all || !focused) && now.as_ref() != text;
        let title = self.title.read(cx);
        if put(&issue.title, title.focus_handle(cx).is_focused(window), title.value()) {
            self.title
                .update(cx, |input, cx| input.set_value(issue.title.clone(), window, cx));
        }
        let body = self.body.read(cx);
        if put(&issue.body, body.focus_handle(cx).is_focused(window), body.value()) {
            self.body
                .update(cx, |input, cx| input.set_value(issue.body.clone(), window, cx));
        }
        if self.plan_shown.as_ref() != issue.plan {
            self.plan_shown = issue.plan.clone().into();
            self.plan_text.update(cx, |text, cx| text.set_text(&issue.plan, cx));
        }
        if (all || !self.editing_plan) && self.plan.read(cx).value().as_ref() != issue.plan {
            self.plan
                .update(cx, |input, cx| input.set_value(issue.plan.clone(), window, cx));
        }
    }

    /// Saves what was typed before another issue takes the fields.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        for field in [Field::Title, Field::Body, Field::Plan] {
            self.save(field, cx);
        }
    }

    fn save(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let (name, old, new) = match field {
            Field::Title => ("title", issue.title, self.title.read(cx).value().trim().to_string()),
            Field::Body => ("body", issue.body, self.body.read(cx).value().to_string()),
            Field::Plan if !self.editing_plan => return,
            Field::Plan => {
                self.editing_plan = false;
                cx.notify();
                ("plan", issue.plan, self.plan.read(cx).value().to_string())
            }
        };
        if new == old || (field == Field::Title && new.is_empty()) {
            return;
        }
        let shown = new.clone();
        self.edit(
            &issue.id,
            json!({ name: new }),
            move |issue| match field {
                Field::Title => issue.title = shown,
                Field::Body => issue.body = shown,
                Field::Plan => issue.plan = shown,
            },
            cx,
        );
    }

    fn edit(&self, id: &str, patch: Value, shown: impl FnOnce(&mut Issue), cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.edit_issue(id, patch, shown, cx));
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown.clone() else { return };
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, id) = (view.clone(), id.clone());
            alert
                .title("Delete this issue?")
                .description("Its worktree and its branch stay.")
                .show_cancel(true)
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.shown = None;
                        this.data.update(cx, |data, cx| data.delete_issue(&id, cx));
                        this.state.update(cx, |s, cx| s.go(|place| place.issue = None, cx));
                    })
                    .ok();
                    true
                })
        });
    }

    /// Shows the changes in the issue's worktree.
    fn review(&self, issue: &Issue, cx: &mut Context<Self>) {
        let project: SharedString = issue.project_id.clone().into();
        self.state.update(cx, |s, cx| {
            s.go(
                |place| {
                    place.section = Section::Projects;
                    place.project = Some(project);
                    place.session = None;
                    place.project_tab = ProjectTab::Review;
                },
                cx,
            )
        });
    }

    // ---------------------------------------------------------------- left side

    fn status_button(&self, issue: &Issue) -> AnyElement {
        let name = COLUMNS
            .iter()
            .find(|(status, _)| *status == issue.status)
            .map_or("Backlog", |(_, name)| name);
        let (data, id, current) = (self.data.clone(), issue.id.clone(), issue.status.clone());
        Button::new("issue-status")
            .label(name)
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                COLUMNS.iter().fold(menu, |menu, (status, name)| {
                    let (data, id) = (data.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(*name)
                            .checked(current == *status)
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| data.move_issue(&id, status, None, cx));
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn contexts(&self, issue: &Issue, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let linked = issue.contexts.iter().filter_map(|id| data.context(id)).cloned();
        let (hover, entity) = (p.fill_hover, self.data.clone());
        let chips = linked.map(|c| {
            let entity = entity.clone();
            h_flex()
                .id(SharedString::from(format!("issue-context-{}", c.id)))
                .max_w_full()
                .h(px(22.))
                .px(theme::ICON_GAP)
                .gap(theme::XS)
                .rounded(theme::RADIUS_BADGE)
                .bg(p.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(theme::LABEL)
                .child(icons::note().size(px(12.)).text_color(p.dim))
                .child(div().min_w_0().truncate().child(c.title.clone()))
                .on_click(move |_, window, cx| context::open(&entity, &c.project_id, Some(&c), window, cx))
        });
        let all: Vec<(String, String, bool)> = data
            .contexts()
            .iter()
            .filter(|c| c.project_id == issue.project_id)
            .map(|c| (c.id.clone(), c.title.clone(), issue.contexts.contains(&c.id)))
            .collect();
        let (data, id, project, links) = (
            self.data.clone(),
            issue.id.clone(),
            issue.project_id.clone(),
            issue.contexts.clone(),
        );
        let link = Button::new("issue-link-context")
            .icon(icons::plus().size(px(13.)))
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip("Link a context")
            .dropdown_menu(move |menu, _, _| {
                let menu = all.iter().fold(menu, |menu, (context, title, on)| {
                    let mut next = links.clone();
                    if *on {
                        next.retain(|c| c != context);
                    } else {
                        next.push(context.clone());
                    }
                    let (data, id) = (data.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(title.clone())
                            .checked(*on)
                            .on_click(move |_, _, cx| {
                                let (shown, patch) = (next.clone(), json!({ "contexts": next }));
                                data.update(cx, |data, cx| data.edit_issue(&id, patch, |i| i.contexts = shown, cx));
                            }),
                    )
                });
                let (data, project) = (data.clone(), project.clone());
                menu.when(!all.is_empty(), |menu| menu.separator())
                    .item(PopupMenuItem::new("New context…").on_click(move |_, window, cx| {
                        context::open(&data, &project, None, window, cx);
                    }))
            });
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(theme::XS)
            .children(chips)
            .child(link)
            .into_any_element()
    }

    fn details(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let fact = |label: &'static str, value: AnyElement| {
            h_flex()
                .w_full()
                .min_h(px(44.))
                .px(theme::MD)
                .py(theme::ICON_GAP)
                .gap(theme::SM)
                .text_size(theme::CAPTION)
                .child(div().w(px(68.)).flex_none().text_color(p.dim).child(label))
                .child(div().flex_1().min_w_0().child(value))
                .into_any_element()
        };
        let left = |button: AnyElement| h_flex().child(button).into_any_element();
        let (branch, worktree) = place::facts(issue, &self.data, p, cx);
        let plan: AnyElement = if self.editing_plan {
            Textarea::new(&self.plan).into_any_element()
        } else if issue.plan.is_empty() {
            let none = "No plan yet. Discuss the issue, then press Make plan, or write it yourself.";
            place::quiet(none, p)
        } else {
            words(&self.plan_text).into_any_element()
        };
        let section = |name: &'static str, right: Option<AnyElement>| {
            h_flex()
                .h(px(28.))
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.dim)
                        .child(name),
                )
                .children(right)
        };
        let edit_plan = Button::new("issue-plan-edit")
            .label(if self.editing_plan { "Save" } else { "Edit" })
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.editing_plan {
                    this.save(Field::Plan, cx);
                } else {
                    this.editing_plan = true;
                    this.plan.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }
            }))
            .into_any_element();
        let mut facts = vec![
            fact("Status", left(self.status_button(issue))),
            fact("Contexts", self.contexts(issue, p, cx)),
            fact("Branch", branch),
            fact("Worktree", worktree),
        ];
        if issue.worktree.is_some() {
            let issue = issue.clone();
            facts.push(fact(
                "Changes",
                left(
                    Button::new("issue-review")
                        .label("Show the changes")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(cx.listener(move |this, _, _, cx| this.review(&issue, cx)))
                        .into_any_element(),
                ),
            ));
        }
        v_flex()
            .id("issue-details")
            .w(theme::LIST_WIDTH)
            .flex_none()
            .h_full()
            .bg(p.list)
            .child(
                h_flex()
                    .flex_none()
                    .h(theme::TITLEBAR)
                    .px(theme::SM)
                    .child(parts::details_corner(theme::SM))
                    .child(
                        Button::new("issue-back")
                            .label("Board")
                            .icon(icons::chevron_left().size(px(14.)))
                            .ghost()
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click({
                                let state = self.state.clone();
                                move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.issue = None, cx))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        parts::icon_button("issue-delete", icons::trash(), "Delete the issue")
                            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                    ),
            )
            .child(
                div().flex_1().min_h_0().overflow_y_scrollbar().child(
                    v_flex()
                        .px(parts::LIST_INSET)
                        .pb(theme::XXL)
                        .gap(theme::LG)
                        .child(
                            v_flex().gap(theme::XS).child(section("Description", None)).child(
                                div()
                                    .px(theme::MD)
                                    .py(theme::XS)
                                    .rounded(theme::RADIUS_CARD)
                                    .border_1()
                                    .border_color(p.hairline)
                                    .bg(p.surface)
                                    .text_size(theme::MESSAGE)
                                    .child(composer::text_area(&self.body)),
                            ),
                        )
                        .child(parts::card_rows(facts, p))
                        .child(
                            v_flex()
                                .gap(theme::XS)
                                .child(section("Plan", Some(edit_plan)))
                                .child(plan),
                        ),
                ),
            )
            .into_any_element()
    }
}

impl Render for IssueView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            let loading = self.data.read(cx).board.is_none();
            return if loading {
                div().into_any_element()
            } else {
                parts::empty_card(icons::kanban(), "This issue is gone", "It was deleted.", None, &p)
            };
        };
        h_flex()
            .size_full()
            .items_start()
            .child(self.details(&issue, &p, cx))
            .child(self.conversation(&issue, &p, cx))
            .into_any_element()
    }
}

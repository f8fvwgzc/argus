//! The page of one issue. It has two phases on one conversation:
//!
//! - **Planned** (the issue has no worktree): one reading column with the title, the text, the
//!   card "Plan" (the tasks with their files, the plan's text folded under them) and the card
//!   "What Codex gets" (contexts, service, branch, folder), then what was said, and the message
//!   box at the foot. All of it is one list with one scroll: the head is the first row of the
//!   conversation (`talk.rs`). The main button "Start" is in the header.
//! - **Worked on** (it has a worktree): the page is the conversation with the message box, as a
//!   chat. What the issue is lives in a floating panel at the right (`panel.rs`).
//!
//! The header is the same in both: back to the board, the number and the project, the four
//! stages (`stages.rs`), and the main button while it is planned.
//!
//! Title, text and plan are edited in place and saved when the field loses focus. "Ask" and "Make
//! plan" are read-only; "Start" and "Continue work" let the model edit files in the issue's own
//! worktree. Nothing is committed, pushed or posted from this page.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::text::TextViewState;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::{Value, json};

use super::stages::{self, Mark};
use super::{BoardData, context, panel, place, plan, talk::TalkView};
use crate::api::board::{After, Issue};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::words;
use crate::ui::composer::{Drafts, Unsent};
use crate::ui::projects::data::ProjectData;
use crate::ui::providers::{Auto, ProviderData};
use crate::ui::{composer, icons, parts, reader, widgets};

/// A field that is being edited and what it was when the edit began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Title,
    Body,
    Plan,
}

/// Why the work on an issue cannot start now; `None` when "Start" works.
pub(super) fn cannot_start(issue: &Issue) -> Option<String> {
    if issue.is_running() {
        return Some("It is answering. Wait for the answer, or stop it.".into());
    }
    issue.routes.work.error.as_ref().map(|error| error.replace('`', ""))
}

/// The page of the open issue.
pub struct IssueView {
    pub(super) state: Entity<AppState>,
    pub(super) data: Entity<BoardData>,
    pub(super) providers: Entity<ProviderData>,
    /// The chosen project's repository data: its list of worktrees names their branches.
    project: Entity<ProjectData>,
    /// The issue the fields belong to.
    pub(super) shown: Option<SharedString>,
    pub(super) title: Entity<InputState>,
    pub(super) body: Entity<TextareaState>,
    plan: Entity<TextareaState>,
    pub(super) plan_text: Entity<TextViewState>,
    plan_shown: SharedString,
    editing_plan: bool,
    /// The plan's text is unfolded under its tasks.
    pub(super) plan_open: bool,
    /// The panel shows the field of the title in place of its words.
    pub(super) editing_title: bool,
    /// The panel shows the text of the issue.
    pub(super) text_open: bool,
    /// The user folded the panel, or opened it; `None`: as the width of the window says.
    pub(super) panel_choice: Option<bool>,
    /// The issue that is shown had a worktree when it was last looked at.
    had_worktree: Option<bool>,
    /// The issue whose work started while its page was open: its panel slides in, once.
    pub(super) slides: Option<SharedString>,
    pub(super) message: Entity<TextareaState>,
    /// What was written to other issues.
    drafts: Drafts,
    pub(super) talk: Entity<TalkView>,
    /// The findings of a review on their way into the message box.
    pub(super) filling: Option<Task<()>>,
    /// A link of the panel filled the message box with a request to change files: Enter sends
    /// it as work, not as a question that only reads.
    pub(super) for_work: bool,
    _subscriptions: Vec<Subscription>,
}

impl IssueView {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<BoardData>,
        providers: Entity<ProviderData>,
        project: Entity<ProjectData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 16)
                .placeholder("What should change, and how to check it")
        });
        let plan = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 24).placeholder("The plan"));
        let message = composer::input("Ask about this issue", window, cx);
        let talk = cx.new(|cx| TalkView::new(state.clone(), data.clone(), cx));
        // The head of a planned issue is the first row of its conversation, drawn here.
        let page = cx.weak_entity();
        talk.update(cx, |talk, cx| {
            talk.set_head(
                move |window, cx| {
                    page.update(cx, |this, cx| this.planning_head(window, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                },
                cx,
            )
        });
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
            // The list of worktrees arrives: the row "Branch" may name one.
            cx.observe(&project, |_, _, cx| cx.notify()),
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
                    InputEvent::PressEnter { shift: false, .. } => {
                        let has_worktree = this.issue(cx).is_some_and(Issue::has_worktree);
                        this.send(super::conversation::enter_mode(this.for_work, has_worktree), window, cx)
                    }
                    InputEvent::Change => {
                        // An emptied box is no request of a link any more.
                        this.for_work = this.for_work && !composer::text(&this.message, cx).is_empty();
                        cx.notify()
                    }
                    _ => {}
                },
            ),
        ];
        let mut view = Self {
            state,
            data,
            providers,
            project,
            shown: None,
            title,
            body,
            plan,
            plan_text,
            plan_shown: "".into(),
            editing_plan: false,
            plan_open: false,
            editing_title: false,
            text_open: false,
            panel_choice: None,
            had_worktree: None,
            slides: None,
            message,
            drafts: Drafts::default(),
            talk,
            filling: None,
            for_work: false,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    pub(super) fn issue<'a>(&self, cx: &'a App) -> Option<&'a Issue> {
        self.data.read(cx).issue(self.shown.as_ref()?)
    }

    /// The branch the issue's worktree is on, as the list of worktrees of its project has it.
    /// `None`: the list is of another project or not here yet, the worktree is not in it, or it
    /// is on no branch.
    pub(super) fn worktree_branch(&self, issue: &Issue, cx: &App) -> Option<String> {
        let project = self.project.read(cx);
        if project.project_id.as_deref() != Some(issue.project_id.as_str()) {
            return None;
        }
        let folder = issue.worktree.as_deref().filter(|path| !path.is_empty())?;
        project.worktree(folder)?.branch.clone().filter(|name| !name.is_empty())
    }

    /// Follows the open issue: another one fills the fields; news of the same one only the parts
    /// that are not being edited.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = &self.state.read(cx).place;
        let open = place.issue.clone().filter(|_| place.is_board());
        if open.is_some() && open != self.shown {
            self.leave(cx);
            let before = std::mem::replace(&mut self.shown, open.clone());
            self.editing_plan = false;
            self.plan_open = false;
            self.editing_title = false;
            self.text_open = false;
            self.panel_choice = None;
            self.had_worktree = None;
            self.slides = None;
            self.filling = None;
            self.for_work = false;
            self.drafts.switch(&self.message, (before, open.as_ref()), window, cx);
            self.fill(true, window, cx);
        } else if open.is_some() {
            self.fill(false, window, cx);
        }
        let has_worktree = self.issue(cx).map(Issue::has_worktree);
        if let Some(has) = has_worktree {
            // The work started while the page was open: what the issue is moves into the panel.
            if panel::slides_in(self.had_worktree, has) {
                self.slides = self.shown.clone();
                self.panel_choice = None;
            }
            self.had_worktree = Some(has);
        }
        let planned = has_worktree == Some(false);
        self.talk.update(cx, |talk, cx| talk.show(open, planned, cx));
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
        if field == Field::Title && self.editing_title {
            self.editing_title = false;
            cx.notify();
        }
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

    // ---------------------------------------------------------------- what both phases show

    /// The menu of the column the issue stands in: the columns of its project's board, or the
    /// six kinds when the board has none of its own. As a drop on the board, a choice sends the
    /// column only once the engine has told the columns of that board; until then the six kinds
    /// are shown, and the kind alone is sent.
    pub(super) fn status_button(&self, issue: &Issue, p: &Palette, cx: &App) -> AnyElement {
        let board = self.data.read(cx);
        let (columns, now) = (board.columns(Some(&issue.project_id)), board.column_of(issue));
        let own = board.columns_known(&issue.project_id);
        let dot = |color: &str| div().flex_none().size(px(7.)).rounded_full().bg(p.status_named(color));
        let (data, id, p) = (self.data.clone(), issue.id.clone(), *p);
        Button::new("issue-status")
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .child(dot(&now.color))
                    .child(now.name.clone()),
            )
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                columns.iter().fold(menu, |menu, column| {
                    let (data, id, to) = (data.clone(), id.clone(), column.clone());
                    let (name, color) = (column.name.clone(), p.status_named(&column.color));
                    let row = PopupMenuItem::element(move |_, _| {
                        h_flex()
                            .gap(theme::SM)
                            .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                            .child(name.clone())
                    });
                    menu.item(row.checked(column.id == now.id).on_click(move |_, _, cx| {
                        data.update(cx, |data, cx| match own {
                            true => data.move_to_column(&id, &to.id, None, cx),
                            false => data.move_to_kind(&id, &to.kind, None, cx),
                        })
                    }))
                })
            })
            .into_any_element()
    }

    /// The menu of the service the issue is about: the services of its project, and "None". No
    /// menu for a project without services, unless the issue names one from before.
    pub(super) fn service_button(&self, issue: &Issue, cx: &App) -> Option<AnyElement> {
        let project = self.state.read(cx).project(&issue.project_id);
        let services = project.map(|project| project.services.clone()).unwrap_or_default();
        if services.is_empty() && issue.service.is_empty() {
            return None;
        }
        let name = match (issue.service.as_str(), project) {
            ("", _) => "None".to_string(),
            (path, Some(project)) => project.service_name(path).to_string(),
            (path, None) => path.to_string(),
        };
        let (data, id, now) = (self.data.clone(), issue.id.clone(), issue.service.clone());
        let button = Button::new("issue-service")
            .label(name)
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                let set = |path: Option<String>| {
                    let (data, id) = (data.clone(), id.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        data.update(cx, |data, cx| data.set_service(&id, path.as_deref(), cx));
                    }
                };
                let menu = menu.item(PopupMenuItem::new("None").checked(now.is_empty()).on_click(set(None)));
                let menu = if services.is_empty() { menu } else { menu.separator() };
                services.iter().fold(menu, |menu, service| {
                    let lines = [SharedString::from(service.path.clone())];
                    let row = match service.name == service.path {
                        true => PopupMenuItem::new(service.name.clone()),
                        false => PopupMenuItem::element({
                            let (name, lines) = (service.name.clone(), lines.clone());
                            move |_, cx| {
                                let p = theme::palette(cx);
                                v_flex()
                                    .child(name.clone())
                                    .child(div().text_size(theme::LABEL).text_color(p.dim).child(lines[0].clone()))
                            }
                        }),
                    };
                    menu.item(
                        row.checked(service.path == now)
                            .on_click(set(Some(service.path.clone()))),
                    )
                })
            });
        Some(button.into_any_element())
    }

    /// The contexts that go to the model with this issue: each opens on a click and is taken
    /// away with its cross; the plus links another one or writes a new one.
    pub(super) fn contexts(&self, issue: &Issue, p: &Palette, cx: &App) -> AnyElement {
        let data = self.data.read(cx);
        let linked = issue.contexts.iter().filter_map(|id| data.context(id)).cloned();
        let (hover, entity, dim, ink) = (p.fill_hover, self.data.clone(), p.dim, p.ink);
        let chips = linked.map(|c| {
            let (opens, removes) = (entity.clone(), entity.clone());
            let (issue_id, context) = (issue.id.clone(), c.id.clone());
            let left: Vec<String> = issue.contexts.iter().filter(|id| **id != c.id).cloned().collect();
            let remove = div()
                .id(SharedString::from(format!("issue-context-remove-{}", c.id)))
                .flex_none()
                .p(px(2.))
                .rounded(theme::RADIUS_BADGE)
                .text_color(dim)
                .hover(move |s| s.text_color(ink))
                .tooltip(widgets::wide_tip("Take this context away from the issue"))
                .child(icons::dense::close().size(px(10.)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let (shown, patch) = (left.clone(), json!({ "contexts": left }));
                    removes.update(cx, |data, cx| {
                        data.edit_issue(&issue_id, patch, |issue| issue.contexts = shown, cx)
                    });
                });
            h_flex()
                .id(SharedString::from(format!("issue-context-{context}")))
                .max_w_full()
                .h(px(22.))
                .pl(theme::ICON_GAP)
                .pr(px(3.))
                .gap(theme::XS)
                .rounded(theme::RADIUS_BADGE)
                .bg(p.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(theme::LABEL)
                .child(icons::dense::note().size(px(12.)).text_color(p.dim))
                .child(div().min_w_0().truncate().child(c.title.clone()))
                .child(remove)
                .on_click(move |_, window, cx| context::open(&opens, &c.project_id, Some(&c), window, cx))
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
            .tooltip("Add a context")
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

    /// The plan as it is read, or the field it is written in.
    pub(super) fn plan_words(&self) -> AnyElement {
        if self.editing_plan {
            Textarea::new(&self.plan).into_any_element()
        } else {
            words(&self.plan_text).into_any_element()
        }
    }

    /// "Edit" and then "Save" of the plan's text.
    fn edit_plan_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("issue-plan-edit")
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
            .into_any_element()
    }

    // ---------------------------------------------------------------- header

    /// The strip over the page: back to the board, the number and the project, the stages, and
    /// the main button of an issue that is planned.
    fn header(&self, issue: &Issue, marks: [Mark; 4], p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let back = Button::new("issue-back")
            .label("Board")
            .icon(icons::chevron_left().size(px(14.)))
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click({
                let state = self.state.clone();
                move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.issue = None, cx))
            });
        let mut lead = vec![
            back.into_any_element(),
            div()
                .flex_none()
                .font_features(theme::tabular())
                .child(format!("#{}", issue.number))
                .into_any_element(),
        ];
        if let Some(project) = self.state.read(cx).project(&issue.project_id) {
            let (id, name) = (project.id.clone().into(), project.name.clone().into());
            lead.push(reader::project_badge(id, name, &self.state, p));
        }
        let start = (!issue.has_worktree()).then(|| {
            let blocked = cannot_start(issue);
            let what = match &blocked {
                Some(why) => why.clone(),
                None => Auto::of(&[("Start", &issue.routes.work)]).why.join("\n"),
            };
            // An issue that is done is finished, not waiting: its button does not call.
            let done = issue.status == "done";
            Button::new("issue-start")
                .label(if done { "Start again" } else { "Start" })
                .when(!done, |b| b.primary())
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(blocked.is_some())
                .when(!what.is_empty(), |b| b.tooltip(widgets::folded(&what)))
                .on_click(cx.listener(|this, _, window, cx| this.send("work", window, cx)))
        });
        parts::moves_window(h_flex())
            .id("issue-header")
            .flex_none()
            .w_full()
            .h(theme::TITLEBAR)
            .px(theme::LG)
            .gap(theme::MD)
            .bg(theme::gradient(180., p.page_grad))
            .border_b_1()
            .border_color(p.hairline)
            .child(parts::details_corner(theme::LG))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(theme::SM)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .children(lead),
            )
            .child(stages::row(marks, p))
            .children(start)
            .child(
                parts::icon_button("issue-delete", icons::trash(), "Delete the issue")
                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------------- planned

    /// A card of the planning column: a name, what stands at its right, and its rows.
    fn card(name: &'static str, right: Vec<AnyElement>, p: &Palette) -> gpui::Div {
        widgets::pane(p).w_full().child(
            h_flex()
                .w_full()
                .h(px(40.))
                .pl(theme::LG)
                .pr(theme::SM)
                .gap(theme::SM)
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(name),
                )
                .children(right),
        )
    }

    /// The card "Plan": the tasks with their files and a tick box each, the plan's text folded
    /// under them; the text alone for a plan without tasks; one line and "Make plan" for none.
    fn plan_card(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let count = plan::count(issue.tasks_done()).map(|count| {
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(count)
                .into_any_element()
        });
        let right = count.into_iter().chain([self.edit_plan_button(cx)]).collect();
        let card = Self::card("Plan", right, p);
        let inset = |el: AnyElement| div().w_full().px(theme::LG).pb(theme::MD).child(el);
        if self.editing_plan {
            return card.child(inset(self.plan_words())).into_any_element();
        }
        if !issue.tasks.is_empty() {
            let fold = parts::fold_head("issue-plan-fold", "Plan text", "", self.plan_open, p)
                .px(theme::LG)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.plan_open = !this.plan_open;
                    cx.notify();
                }));
            return card
                .child(
                    div()
                        .w_full()
                        .px(theme::LG)
                        .pb(theme::SM)
                        .child(plan::list(issue, &self.data, false, p, cx)),
                )
                .when(!issue.plan.is_empty(), |card| {
                    card.child(div().w_full().border_t_1().border_color(p.hairline).child(fold))
                        .when(self.plan_open, |card| card.child(inset(self.plan_words())))
                })
                .into_any_element();
        }
        if !issue.plan.is_empty() {
            return card.child(inset(self.plan_words())).into_any_element();
        }
        let route = &issue.routes.plan;
        let make = Button::new("issue-plan-make")
            .label("Make plan")
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(issue.is_running() || route.error.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.send("plan", window, cx)));
        card.child(
            h_flex()
                .w_full()
                .px(theme::LG)
                .pb(theme::MD)
                .gap(theme::MD)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child("No plan yet. Talk it through first, or let it write one."),
                )
                .child(make),
        )
        .into_any_element()
    }

    /// A row of a card or of the panel: what it is, and its value.
    pub(super) fn fact(label: &'static str, value: AnyElement, label_width: f32, p: &Palette) -> gpui::Div {
        h_flex()
            .w_full()
            .min_h(px(34.))
            .gap(theme::SM)
            .text_size(theme::CAPTION)
            .child(div().w(px(label_width)).flex_none().text_color(p.dim).child(label))
            .child(div().flex_1().min_w_0().child(value))
    }

    /// The card "What Codex gets": the contexts, the service, and where the work will be.
    fn gets_card(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let left = |button: AnyElement| h_flex().child(button).into_any_element();
        let (branch, worktree) = place::facts(issue, self.worktree_branch(issue, cx), &self.data, p, cx);
        let mut rows = vec![("Contexts", self.contexts(issue, p, cx))];
        if let Some(service) = self.service_button(issue, cx) {
            rows.push(("Service", left(service)));
        }
        rows.push(("Branch", branch));
        rows.push(("Folder", worktree));
        let rows = rows.into_iter().map(|(label, value)| {
            Self::fact(label, value, 76., p)
                .px(theme::LG)
                .py(px(3.))
                .border_t_1()
                .border_color(p.hairline)
        });
        Self::card("What Codex gets", Vec::new(), p)
            .children(rows)
            .into_any_element()
    }

    /// The head of a planned issue: the first row of its conversation. Title and text are
    /// edited in place.
    fn planning_head(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            return div().into_any_element();
        };
        // The component's own line is too low for a title: it cuts the lower part of y and g.
        let title = div().w_full().min_w_0().font_weight(FontWeight::SEMIBOLD).child(
            Input::new(&self.title)
                .appearance(false)
                .px_0()
                .line_height(px(28.))
                .text_size(theme::TITLE),
        );
        let invitation = self.talk.read(cx).invitation(&issue).map(|(who, how)| {
            v_flex()
                .w_full()
                .pt(theme::SM)
                .gap(px(2.))
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(div().font_weight(FontWeight::MEDIUM).text_color(p.ink).child(who))
                .child(how)
        });
        v_flex()
            .w_full()
            .gap(theme::LG)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(title)
                    .child(h_flex().child(self.status_button(&issue, &p, cx)))
                    .child(
                        div()
                            .w_full()
                            .pt(theme::XS)
                            .text_size(theme::MESSAGE)
                            .child(composer::text_area(&self.body)),
                    ),
            )
            .child(self.plan_card(&issue, &p, cx))
            .child(self.gets_card(&issue, &p, cx))
            .children(invitation)
            .into_any_element()
    }
}

impl Render for IssueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            let loading = self.data.read(cx).board.is_none();
            return if loading {
                div().into_any_element()
            } else {
                // No header here, so the way back to the board is in the card.
                let state = self.state.clone();
                let back = Button::new("issue-gone-back")
                    .label("Board")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.issue = None, cx)))
                    .into_any_element();
                parts::empty_card(icons::kanban(), "This issue is gone", "It was deleted.", Some(back), &p)
            };
        };
        let after = self.data.read(cx).after(&issue.id).cloned();
        let after: Option<&After> = after.as_deref();
        let marks = stages::marks(&issue, after);
        let header = self.header(&issue, marks, &p, cx);
        let width = window.viewport_size().width.as_f32();
        let open = issue.has_worktree() && panel::is_open(self.panel_choice, width);
        let talk = self.conversation(&issue, panel::foot_room(open, width), &p, cx);
        let page = if issue.has_worktree() {
            let room = panel::keeps_room(open, width);
            let floating = match open {
                true => self.panel(&issue, after, &p, cx),
                false => self.tab(&issue, &p, cx),
            };
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    h_flex()
                        .size_full()
                        .child(talk)
                        .when(room, |row| row.child(div().flex_none().h_full().w(panel::ROOM))),
                )
                .child(floating)
        } else {
            div().flex_1().min_h_0().child(talk)
        };
        v_flex()
            .size_full()
            .bg(p.window)
            .child(header)
            .child(page)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_says_why_it_cannot_start() {
        let mut issue = Issue::default();
        assert_eq!(
            cannot_start(&issue),
            None,
            "an older engine names no routes: it may start"
        );
        issue.routes.work.error = Some("Codex is not signed in. Run `codex login` in Terminal.".into());
        assert_eq!(
            cannot_start(&issue).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        // Asking and planning may work where the work cannot start.
        issue.routes.discuss.error = None;
        assert!(cannot_start(&issue).is_some());
        // An answer that is being written comes first: it ends, the other reason stays.
        issue.run.state = "running".into();
        assert_eq!(
            cannot_start(&issue).as_deref(),
            Some("It is answering. Wait for the answer, or stop it.")
        );
        issue.routes.work.error = None;
        assert!(cannot_start(&issue).is_some());
        issue.run.state = "idle".into();
        assert_eq!(cannot_start(&issue), None);
    }
}

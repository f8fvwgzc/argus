//! Settings > Board: the statuses of a project's board, which are its columns. A project is
//! picked (the chosen one first), and its statuses are a list: a name, a kind, one of eight
//! colours, a place in the order. Nothing is sent before "Save"; the engine checks the list and
//! its refusal is shown in the words of this page ("Status 6: …", where the engine says
//! "column 6: …"). What was changed and not saved waits per project while the app runs.
//!
//! A status has a **kind**, one of the six the engine knows: Argus moves an issue by its kind
//! (to the first status of kind "Todo" when its plan is saved, of kind "In progress" when work
//! starts), and the rules of the AI providers go by it. An engine before 0.6.0 has no statuses
//! of a project's own: the page says so and offers nothing.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use super::BoardData;
use super::data::cards;
use crate::api::board::{Column, KINDS};
use crate::state::AppState;
use crate::theme::{self, Palette, StatusColor};
use crate::ui::overlay::{ButtonHeights as _, Notice};
use crate::ui::settings::{group, setting_row};
use crate::ui::widgets::{self, Tone};
use crate::ui::{icons, parts};

/// The most statuses a board can have, as the engine checks it.
pub const MOST: usize = 12;

/// The box around a colour mark of a status: what a click on the mark hits. It is a control
/// without words, so it is as large as a button that is an icon only.
const COLOR_MARK: Pixels = theme::BUTTON_SMALL;
/// The ring of a colour mark, in the middle of its box: what is seen of it.
const COLOR_RING: Pixels = px(18.);

/// A kind in plain words: spelled as the status a board starts with of that kind.
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "backlog" => "Backlog",
        "todo" => "Todo",
        "in_progress" => "In progress",
        "hold" => "On hold",
        "done" => "Done",
        "canceled" => "Canceled",
        _ => "Backlog",
    }
}

/// What a kind means to Argus, for its row in the menu.
fn kind_hint(kind: &str) -> &'static str {
    match kind {
        "todo" => "Planned. An issue in the backlog moves here when its plan is saved.",
        "in_progress" => "Started. An issue moves here when work on it starts.",
        "hold" => "Waiting for something.",
        "done" => "Finished. It no longer counts as open.",
        "canceled" => "Given up. It no longer counts as open.",
        _ => "Not planned yet. A new issue starts here.",
    }
}

/// The engine's refusal of a list in the words of this page: the engine calls a status a column
/// and names the fields of its JSON. "column 6: the name … is taken by another column" reads
/// "Status 6: the name … is taken by another status". Other words stay as they come.
fn refusal(words: &str) -> String {
    let words = words.replace("`name`", "the name");
    let mut said = String::with_capacity(words.len() + 8);
    let mut rest = words.as_str();
    while let Some(at) = rest.find("column") {
        let (before, after) = (&rest[..at], &rest[at + "column".len()..]);
        let plural = after.starts_with('s');
        let after_word = &after[usize::from(plural)..];
        // Whole words only, and not the name of a field (`columns`).
        let inside = |c: char| c.is_alphanumeric() || c == '_' || c == '`';
        let whole = !before.chars().next_back().is_some_and(inside) && !after_word.chars().next().is_some_and(inside);
        said.push_str(before);
        match (whole, plural) {
            (false, _) => said.push_str("column"),
            (true, false) => said.push_str("status"),
            (true, true) => said.push_str("statuses"),
        }
        rest = if whole { after_word } else { after };
    }
    said.push_str(rest);
    let mut letters = said.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => said,
    }
}

/// The name of a colour, as the tooltip of its dot says it.
fn color_label(color: StatusColor) -> &'static str {
    match color {
        StatusColor::Grey => "Grey",
        StatusColor::Navy => "Navy",
        StatusColor::Blue => "Blue",
        StatusColor::Teal => "Teal",
        StatusColor::Green => "Green",
        StatusColor::Amber => "Amber",
        StatusColor::Red => "Red",
        StatusColor::Violet => "Violet",
    }
}

/// A name no status of the list has: "New status", then "New status 2" and so on. The engine
/// takes capital letters as the same.
fn fresh_name(columns: &[Column]) -> String {
    let taken = |name: &str| columns.iter().any(|c| c.name.trim().eq_ignore_ascii_case(name));
    let numbered = (2..).map(|n| format!("New status {n}"));
    std::iter::once("New status".to_string())
        .chain(numbered)
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// A colour no status of the list has yet; grey when all are taken.
fn fresh_color(columns: &[Column]) -> StatusColor {
    let taken = |color: &StatusColor| columns.iter().any(|c| c.color == color.name());
    // Grey is the colour of what has none: offered last.
    let mut offered = StatusColor::ALL.into_iter().skip(1);
    offered.find(|color| !taken(color)).unwrap_or_default()
}

/// The status "Add status" appends: without an id (the engine makes one), of the kind for what
/// is planned and not started.
fn new_column(columns: &[Column]) -> Column {
    Column {
        id: String::new(),
        name: fresh_name(columns),
        kind: "todo".into(),
        color: fresh_color(columns).name().into(),
    }
}

/// Where the row at `at` of `len` rows lands when it is moved `by` one up or down; `None` at
/// the end it would leave.
fn moved(len: usize, at: usize, by: isize) -> Option<usize> {
    at.checked_add_signed(by).filter(|to| at < len && *to < len)
}

/// The list as it is sent: names without spaces around them, as the engine keeps them.
fn cleaned(columns: &[Column]) -> Vec<Column> {
    let clean = |column: &Column| Column {
        name: column.name.trim().to_string(),
        ..column.clone()
    };
    columns.iter().map(clean).collect()
}

/// The list is the engine's: nothing waits to be saved.
fn same(draft: &[Column], saved: &[Column]) -> bool {
    cleaned(draft) == saved
}

/// The projects in the order of the picker: the chosen one first, then the others as they are.
fn chosen_first<T>(mut projects: Vec<(String, T)>, chosen: Option<&str>) -> Vec<(String, T)> {
    if let Some(at) = projects.iter().position(|(id, _)| Some(id.as_str()) == chosen) {
        let chosen = projects.remove(at);
        projects.insert(0, chosen);
    }
    projects
}

/// What the page says in place of the list when the engine has no statuses of a project's own.
/// `has`: [`BoardData::engine_has_columns`].
fn engine_note(has: Option<bool>) -> Option<&'static str> {
    (has == Some(false)).then_some("This engine is older than the app. Statuses cannot be changed until it is updated.")
}

/// A status in the list.
struct Row {
    /// Its own on this page, for the ids of its controls: it keeps it when it moves.
    key: usize,
    /// The id of the column; empty: a new one.
    id: String,
    name: Entity<InputState>,
    kind: String,
    color: String,
    _typed: Subscription,
}

/// Settings > Board.
pub struct StatusesPage {
    state: Entity<AppState>,
    data: Entity<BoardData>,
    /// The project whose statuses are shown.
    project: Option<String>,
    rows: Vec<Row>,
    /// The engine's list for that project: what the rows are compared with.
    saved: Arc<Vec<Column>>,
    /// What was changed for another project and not saved, by project id.
    drafts: HashMap<String, Vec<Column>>,
    keys: usize,
    saving: bool,
    /// Why the engine refused the list, in the words of this page ([`refusal`]).
    error: Option<SharedString>,
    /// The page was on the screen the last time the place changed.
    shown: bool,
    _subscriptions: Vec<Subscription>,
}

impl StatusesPage {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&data, window, |this, _, window, cx| this.follow(window, cx)),
        ];
        let mut page = Self {
            state,
            data,
            project: None,
            rows: Vec::new(),
            saved: Arc::new(Vec::new()),
            drafts: HashMap::new(),
            keys: 0,
            saving: false,
            error: None,
            shown: false,
            _subscriptions: subscriptions,
        };
        page.follow(window, cx);
        page
    }

    /// Keeps the page in step with the place and with the engine: on arrival it shows the chosen
    /// project (the board's "Statuses" button leads here), and a list nobody changed follows
    /// what the engine has.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shown, chosen, first, listed) = {
            let state = self.state.read(cx);
            (
                state.shows_board_settings(),
                state.chosen_project().map(|id| id.to_string()),
                state.projects_sorted().first().map(|project| project.id.clone()),
                self.project.as_ref().is_some_and(|id| state.project(id).is_some()),
            )
        };
        let arrived = shown && !std::mem::replace(&mut self.shown, shown);
        if !shown {
            return;
        }
        match (arrived, chosen, listed) {
            (true, Some(chosen), _) => self.pick(chosen, window, cx),
            // No project is shown yet, or the one that was is gone.
            (_, chosen, false) => match chosen.or(first) {
                Some(project) => self.pick(project, window, cx),
                None => self.project = None,
            },
            _ => {}
        }
        let Some(project) = self.project.clone() else {
            return cx.notify();
        };
        let list = self.data.read(cx).columns(Some(&project));
        if *list != *self.saved {
            let untouched = !self.changed(cx);
            self.saved = list;
            if untouched && !self.saving {
                self.fill(&self.saved.to_vec(), window, cx);
            }
        }
        cx.notify();
    }

    /// Shows the statuses of another project. What was changed for the one that is left waits.
    fn pick(&mut self, project: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.as_deref() == Some(project.as_str()) {
            return;
        }
        if let Some(left) = self.project.take()
            && self.changed(cx)
        {
            self.drafts.insert(left, self.columns(cx));
        }
        let (list, known) = {
            let data = self.data.read(cx);
            (data.columns(Some(&project)), data.columns_known(&project))
        };
        // The board's poll asks for this project's columns while the page is shown: a first
        // call that failed is tried again, also when another project is chosen in the sidebar.
        self.data.update(cx, |data, cx| {
            data.columns_page(Some(&project));
            if !known {
                data.ask_columns(&project, cx);
            }
        });
        self.saved = list;
        let rows = self.drafts.remove(&project).unwrap_or_else(|| self.saved.to_vec());
        (self.project, self.error) = (Some(project), None);
        self.fill(&rows, window, cx);
        cx.notify();
    }

    /// Makes the rows of this list.
    fn fill(&mut self, columns: &[Column], window: &mut Window, cx: &mut Context<Self>) {
        self.rows = columns.iter().map(|column| self.row(column, window, cx)).collect();
    }

    fn row(&mut self, column: &Column, window: &mut Window, cx: &mut Context<Self>) -> Row {
        self.keys += 1;
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Name")
                .default_value(column.name.clone())
        });
        let typed = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.save(window, cx),
            _ => {}
        });
        Row {
            key: self.keys,
            id: column.id.clone(),
            name,
            kind: column.kind.clone(),
            color: column.color.clone(),
            _typed: typed,
        }
    }

    /// The list as the rows have it.
    fn columns(&self, cx: &Context<Self>) -> Vec<Column> {
        let column = |row: &Row| Column {
            id: row.id.clone(),
            name: row.name.read(cx).value().to_string(),
            kind: row.kind.clone(),
            color: row.color.clone(),
        };
        self.rows.iter().map(column).collect()
    }

    /// Something waits to be saved.
    fn changed(&self, cx: &Context<Self>) -> bool {
        !same(&self.columns(cx), &self.saved)
    }

    fn at(&self, key: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.key == key)
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.len() >= MOST {
            return;
        }
        let row = self.row(&new_column(&self.columns(cx)), window, cx);
        row.name.update(cx, |input, cx| input.focus(window, cx));
        self.rows.push(row);
        cx.notify();
    }

    fn remove(&mut self, key: usize, cx: &mut Context<Self>) {
        if let Some(at) = self.at(key).filter(|_| self.rows.len() > 1) {
            self.rows.remove(at);
            cx.notify();
        }
    }

    fn shift(&mut self, key: usize, by: isize, cx: &mut Context<Self>) {
        if let Some((at, to)) = self.at(key).and_then(|at| Some((at, moved(self.rows.len(), at, by)?))) {
            self.rows.swap(at, to);
            cx.notify();
        }
    }

    fn change(&mut self, key: usize, change: impl FnOnce(&mut Row), cx: &mut Context<Self>) {
        if let Some(at) = self.at(key) {
            change(&mut self.rows[at]);
            cx.notify();
        }
    }

    /// Back to what the engine has.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.fill(&self.saved.to_vec(), window, cx);
        cx.notify();
    }

    /// Sends the whole list. The engine's answer is the list from then on; its refusal is shown
    /// under the list, in the words of this page; the list stays as it was typed.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if self.saving || !self.changed(cx) {
            return;
        }
        let columns = cleaned(&self.columns(cx));
        (self.saving, self.error) = (true, None);
        cx.notify();
        let told = self
            .data
            .update(cx, |data, cx| data.save_columns(&project, columns, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(saved) = told.await else { return };
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match saved {
                    Ok(()) if this.project.as_deref() == Some(project.as_str()) => {
                        this.saved = this.data.read(cx).columns(Some(&project));
                        this.fill(&this.saved.to_vec(), window, cx);
                        Notice::ok("The statuses are saved.").show(window, cx);
                    }
                    // Another project is shown meanwhile: nothing of this one waits any more.
                    Ok(()) => drop(this.drafts.remove(&project)),
                    Err(words) => this.error = Some(refusal(&words).into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------------------------------------------------------------- what is drawn

    /// The button that picks the project: the chosen one first.
    fn picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let chosen = state.chosen_project().map(|id| id.to_string());
        let projects: Vec<(String, String)> = state
            .projects_sorted()
            .into_iter()
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        let projects = chosen_first(projects, chosen.as_deref());
        let shown = self.project.clone();
        let name = shown
            .as_ref()
            .and_then(|id| projects.iter().find(|(other, _)| other == id))
            .map_or_else(|| "Pick a project".to_string(), |(_, name)| name.clone());
        let view = cx.entity();
        Button::new("statuses-project")
            .label(name)
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                projects.iter().fold(menu, |menu, (id, name)| {
                    let (view, id) = (view.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(shown.as_deref() == Some(id.as_str()))
                            .on_click(move |_, window, cx| {
                                let id = id.clone();
                                view.update(cx, |this, cx| this.pick(id, window, cx));
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// One status: its name, its kind, its colour, how many issues stand in it, and its buttons.
    fn status(&self, at: usize, issues: usize, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[at];
        let (key, last) = (row.key, self.rows.len() - 1);
        let view = cx.entity();
        let kind = {
            let (view, current) = (view.clone(), row.kind.clone());
            let p = *p;
            Button::new(("status-kind", key))
                .label(kind_label(&row.kind))
                .dropdown_caret(true)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .tooltip("The kind Argus takes it for")
                .dropdown_menu(move |menu, _, _| {
                    KINDS.into_iter().fold(menu, |menu, kind| {
                        let view = view.clone();
                        let item = parts::menu_item(kind_label(kind), &[kind_hint(kind).into()], &p);
                        menu.item(item.checked(current == kind).on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| this.change(key, |row| row.kind = kind.to_string(), cx));
                        }))
                    })
                })
        };
        // What is clicked is the whole box around a mark, 24 by 24 as every button that is
        // an icon only; what is seen is the ring of 18 in its middle, as before.
        let colors = StatusColor::ALL.map(|color| {
            let on = StatusColor::from_name(&row.color).unwrap_or_default() == color;
            let (ring, hover) = (p.ink, p.line_strong);
            let id = SharedString::from(format!("status-color-{key}-{}", color.name()));
            let mark = h_flex()
                .flex_none()
                .size(COLOR_RING)
                .justify_center()
                .rounded_full()
                .border_1()
                .when(on, |s| s.border_color(ring))
                .when(!on, |s| {
                    s.border_color(gpui::transparent_black())
                        .group_hover(id.clone(), move |s| s.border_color(hover))
                })
                .child(div().size(px(10.)).rounded_full().bg(p.status_color(color)));
            h_flex()
                .id(id.clone())
                .group(id)
                .flex_none()
                .size(COLOR_MARK)
                .justify_center()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(color_label(color)).build(window, cx))
                .child(mark)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change(key, |row| row.color = color.name().to_string(), cx);
                }))
        });
        let small = |id: &'static str, icon: gpui_component::Icon, words: &'static str| {
            Button::new((id, key)).icon(icon).ghost().dense_icon().tooltip(words)
        };
        h_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                div()
                    .flex_1()
                    .min_w(px(110.))
                    .child(Input::new(&row.name).small().disabled(self.saving)),
            )
            .child(div().flex_none().w(px(116.)).child(kind))
            .child(h_flex().flex_none().children(colors))
            .child(
                div()
                    .flex_none()
                    .w(px(52.))
                    .text_right()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .when(issues > 0, |s| s.child(widgets::counted(issues, "issue"))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(
                        small("status-up", icons::dense_kit(IconName::ChevronUp), "Move up")
                            .disabled(at == 0)
                            .on_click(cx.listener(move |this, _, _, cx| this.shift(key, -1, cx))),
                    )
                    .child(
                        small("status-down", icons::dense_kit(IconName::ChevronDown), "Move down")
                            .disabled(at == last)
                            .on_click(cx.listener(move |this, _, _, cx| this.shift(key, 1, cx))),
                    )
                    .child(
                        small("status-remove", icons::dense::trash(), "Remove")
                            .disabled(last == 0)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(key, cx))),
                    ),
            )
            .into_any_element()
    }

    /// The list and what is under it.
    fn editor(&self, project: &str, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let changed = self.changed(cx);
        // How many issues stand in each status the engine has, by its id.
        let counts: HashMap<String, usize> = {
            let issues = self.data.read(cx).issues();
            let count = |at: usize| cards(issues, &self.saved, at, Some(project)).len();
            self.saved
                .iter()
                .enumerate()
                .map(|(at, column)| (column.id.clone(), count(at)))
                .collect()
        };
        let rows = (0..self.rows.len())
            .map(|at| {
                let issues = counts.get(&self.rows[at].id).copied().unwrap_or(0);
                self.status(at, issues, p, cx)
            })
            .collect();
        let busy = self.saving;
        let under = h_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                Button::new("statuses-add")
                    .label("Add status")
                    .icon(icons::plus().size(px(13.)))
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .disabled(self.rows.len() >= MOST || busy)
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .when(changed && !busy, |s| s.child("Not saved yet")),
            )
            .child(
                Button::new("statuses-reset")
                    .label("Reset changes")
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .disabled(!changed || busy)
                    .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
            )
            .child(
                Button::new("statuses-save")
                    .label("Save")
                    .primary()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(busy)
                    .disabled(!changed || busy)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .into_any_element();
        let mut page = vec![group(Some("Statuses"), rows, p), under];
        // A kind without a status: its issues stand in the first status, which the page says
        // before Save and for as long as it is so.
        let used: Vec<String> = {
            let issues = self.data.read(cx).issues().iter();
            let of_project = issues.filter(|issue| issue.project_id == project);
            of_project.map(|issue| issue.status.clone()).collect()
        };
        if let Some(warning) = missing_kinds(&self.columns(cx), &used) {
            page.push(widgets::text_banner(Tone::Warn, warning, p));
        }
        if let Some(error) = &self.error {
            page.push(widgets::text_banner(Tone::Bad, error.clone(), p));
        }
        page
    }
}

impl Render for StatusesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let quiet = |text: SharedString| {
            div()
                .w_full()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(text)
                .into_any_element()
        };
        let (older, known, error) = {
            let data = self.data.read(cx);
            (
                engine_note(data.engine_has_columns()),
                self.project.as_ref().is_some_and(|id| data.columns_known(id)),
                data.error.clone(),
            )
        };
        let mut page: Vec<AnyElement> = Vec::new();
        match (older, self.project.clone()) {
            (Some(older), _) => page.push(widgets::text_banner(Tone::Warn, older, &p)),
            (None, None) => page.push(quiet(
                "No project yet. Open a folder as a project; its board starts with six statuses, which are set here."
                    .into(),
            )),
            (None, Some(project)) => {
                let picker = self.picker(cx);
                page.push(group(
                    None,
                    vec![setting_row(
                        "Project",
                        Some("The board whose statuses are set here.".into()),
                        picker,
                        &p,
                    )],
                    &p,
                ));
                page.push(quiet(
                    "Each status has a kind that Argus uses for its own moves. Issues of a removed status go to the \
                     first status of the same kind. When no status of that kind is left, they stand in the first \
                     status of the board and keep their kind."
                        .into(),
                ));
                match (known, error) {
                    (true, _) => page.extend(self.editor(&project, &p, cx)),
                    (false, Some(error)) => page.push(widgets::text_banner(Tone::Bad, error, &p)),
                    (false, None) => page.push(quiet("Loading the statuses.".into())),
                }
            }
        }
        v_flex().w_full().gap(theme::LG).children(page)
    }
}

/// The warning about kinds that have no status in `columns`: the two kinds Argus moves issues to
/// by itself (Todo when a plan is saved, In progress when work starts) and every kind an issue
/// of the project has (`used`: their kinds). Such issues stand in the first status of the board.
/// `None`: every one of these kinds has a status.
fn missing_kinds(columns: &[Column], used: &[String]) -> Option<String> {
    let needed = |kind: &str| matches!(kind, "todo" | "in_progress") || used.iter().any(|k| k == kind);
    let has = |kind: &str| columns.iter().any(|column| column.kind == kind);
    let missing: Vec<&str> = KINDS
        .iter()
        .copied()
        .filter(|kind| needed(kind) && !has(kind))
        .map(kind_label)
        .collect();
    let (last, first) = missing.split_last()?;
    Some(match first.is_empty() {
        true => format!("No status has the kind {last}. Issues of that kind stand in the first status of the board."),
        false => format!(
            "No status has the kind {} or {last}. Issues of those kinds stand in the first status of the board.",
            first.join(", ")
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::default_columns;

    #[test]
    fn a_colour_mark_is_a_click_target_of_24_by_24() {
        // No control that is clicked is smaller than the smallest button.
        assert_eq!(COLOR_MARK, px(24.));
        assert!(COLOR_MARK >= theme::BUTTON_SMALL);
        // What is seen stays the ring of 18 with the dot of 10 in it.
        assert!(COLOR_RING < COLOR_MARK);
        // The marks of one status stand box by box, with no gap between the boxes.
        assert_eq!(COLOR_MARK * StatusColor::ALL.len() as f32, px(192.));
    }

    #[test]
    fn a_kind_without_a_status_is_warned_about() {
        let six = default_columns();
        assert_eq!(missing_kinds(&six, &["done".to_string()]), None);
        // The only status of kind Done is removed while an issue is done.
        let no_done: Vec<Column> = six.iter().filter(|c| c.kind != "done").cloned().collect();
        assert_eq!(
            missing_kinds(&no_done, &["done".to_string()]).as_deref(),
            Some("No status has the kind Done. Issues of that kind stand in the first status of the board.")
        );
        // A kind nobody uses may go without a word, but not the two Argus moves issues to.
        assert_eq!(missing_kinds(&no_done, &["backlog".to_string()]), None);
        let few: Vec<Column> = six.iter().filter(|c| c.kind == "backlog").cloned().collect();
        assert_eq!(
            missing_kinds(&few, &["hold".to_string()]).as_deref(),
            Some(
                "No status has the kind Todo, In progress or On hold. Issues of those kinds stand in the first \
                 status of the board."
            )
        );
    }

    fn column(id: &str, name: &str, kind: &str, color: &str) -> Column {
        Column {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            color: color.into(),
        }
    }

    #[test]
    fn every_kind_has_plain_words() {
        let labels: Vec<&str> = KINDS.iter().map(|kind| kind_label(kind)).collect();
        assert_eq!(
            labels,
            ["Backlog", "Todo", "In progress", "On hold", "Done", "Canceled"]
        );
        for kind in KINDS {
            let hint = kind_hint(kind);
            assert!(hint.ends_with('.') && !hint.contains('!'), "{hint}");
        }
        // The two kinds Argus moves issues to say so.
        assert!(kind_hint("todo").contains("plan is saved"));
        assert!(kind_hint("in_progress").contains("work on it starts"));
        // A kind of a later engine reads as the first one.
        assert_eq!(kind_label("later"), "Backlog");
    }

    #[test]
    fn a_refusal_of_the_engine_is_said_in_the_words_of_the_page() {
        assert_eq!(
            refusal("column 6: the name \"ideas\" is taken by another column (capital letters make no difference)"),
            "Status 6: the name \"ideas\" is taken by another status (capital letters make no difference)"
        );
        assert_eq!(
            refusal("column 2: `name` is empty, give the column a name"),
            "Status 2: the name is empty, give the status a name"
        );
        assert_eq!(
            refusal("column 3: `name` has 44 characters, at most 40 are allowed"),
            "Status 3: the name has 44 characters, at most 40 are allowed"
        );
        // The name of a field stays, and so does a word that only holds "column".
        assert_eq!(
            refusal("`columns` has 13 columns, a board has between 1 and 12"),
            "`columns` has 13 statuses, a board has between 1 and 12"
        );
        assert_eq!(
            refusal("no such column_id in columnar data"),
            "No such column_id in columnar data"
        );
        // What says nothing about columns is only begun with a capital letter.
        assert_eq!(refusal("Argus is not running."), "Argus is not running.");
        assert_eq!(refusal(""), "");
    }

    #[test]
    fn a_new_status_has_a_free_name_a_free_colour_and_no_id() {
        let six = default_columns();
        let new = new_column(&six);
        assert_eq!(
            (new.id.as_str(), new.name.as_str(), new.kind.as_str()),
            ("", "New status", "todo")
        );
        // The six use grey, blue, navy, amber and green: teal is the first one free.
        assert_eq!(new.color, "teal");
        let mut list = six.clone();
        list.push(new);
        assert_eq!(new_column(&list).name, "New status 2");
        assert_eq!(new_column(&list).color, "red");
        // The engine takes capital letters as the same, and spaces around a name as none.
        list[6].name = " NEW STATUS ".into();
        list.push(column("", "new status 2", "todo", "red"));
        let third = new_column(&list);
        assert_eq!((third.name.as_str(), third.color.as_str()), ("New status 3", "violet"));
        // Every colour is taken: grey.
        list.push(column("", "A", "todo", "violet"));
        assert_eq!(new_column(&list).color, "grey");
        assert!(StatusColor::from_name(&new_column(&[]).color).is_some());
    }

    #[test]
    fn a_status_moves_one_place_and_stays_at_the_ends() {
        assert_eq!(moved(5, 2, -1), Some(1));
        assert_eq!(moved(5, 2, 1), Some(3));
        assert_eq!(moved(5, 0, -1), None, "the first one cannot go up");
        assert_eq!(moved(5, 4, 1), None, "the last one cannot go down");
        assert_eq!(moved(1, 0, 1), None);
        assert_eq!(moved(3, 7, -1), None, "no such row");
    }

    #[test]
    fn only_a_real_change_waits_to_be_saved() {
        let saved = default_columns();
        let mut draft = saved.clone();
        assert!(same(&draft, &saved));
        // Spaces around a name are not sent, so they are no change.
        draft[1].name = "  Todo ".into();
        assert!(same(&draft, &saved));
        assert_eq!(cleaned(&draft)[1].name, "Todo");
        draft[1].name = "Next up".into();
        assert!(!same(&draft, &saved), "a name");
        let mut draft = saved.clone();
        draft[2].color = "violet".into();
        assert!(!same(&draft, &saved), "a colour");
        let mut draft = saved.clone();
        draft[3].kind = "in_progress".into();
        assert!(!same(&draft, &saved), "a kind");
        let mut draft = saved.clone();
        draft.swap(0, 1);
        assert!(!same(&draft, &saved), "the order");
        let mut draft = saved.clone();
        draft.pop();
        assert!(!same(&draft, &saved), "one less");
        draft.push(new_column(&draft));
        assert!(!same(&draft, &saved), "another one in its place");
    }

    #[test]
    fn the_picker_lists_the_chosen_project_first() {
        let projects = || {
            vec![
                ("a".to_string(), "argus-demo"),
                ("s".to_string(), "shop-mono"),
                ("p".to_string(), "payments-api"),
            ]
        };
        let names = |chosen| -> Vec<&str> {
            chosen_first(projects(), chosen)
                .into_iter()
                .map(|(_, name)| name)
                .collect()
        };
        assert_eq!(names(Some("s")), ["shop-mono", "argus-demo", "payments-api"]);
        assert_eq!(names(Some("a")), ["argus-demo", "shop-mono", "payments-api"]);
        // All projects, or one that is gone: the order they have.
        assert_eq!(names(None), ["argus-demo", "shop-mono", "payments-api"]);
        assert_eq!(names(Some("gone")), ["argus-demo", "shop-mono", "payments-api"]);
    }

    #[test]
    fn an_older_engine_is_told_and_one_that_has_not_answered_is_not() {
        let words = engine_note(Some(false)).unwrap();
        assert!(words.contains("older") && words.contains("cannot be changed"));
        assert_eq!(engine_note(Some(true)), None);
        assert_eq!(engine_note(None), None, "not answered yet");
    }
}

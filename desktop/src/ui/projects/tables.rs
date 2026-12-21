//! The Tables page of a project: the databases its files describe, read by `POST schema`.
//!
//! The list of the tables, one table with everything that is known about it, and the diagram of the foreign
//! keys. The words and rows are in `tables_text.rs`, the diagram in `diagram_view.rs`.

use std::collections::HashSet;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::table::{TableEvent, TableState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use super::blank::Blank;
use super::data::{Remote, ask_schema, load_bytes};
use super::diagram_view::{DiagramView, Picked};
use super::plain_table::{Cell, Kind, PlainTable};
use super::tables_text::{self as text, Entry};
use crate::api::schema::{Database, Known};
use crate::state::{AppState, ProjectTab, Section};
use crate::theme::{self, Palette};
use crate::ui::rules::{ROW, content_width};
use crate::ui::sheet::{Col, Fact, facts, fit, rows_that_fit, sheet, table_box};
use crate::ui::{cache, icons, parts, widgets};

/// What the page has over a table: the header of the project, the tools and the numbers.
const ABOVE: f32 = 420.;
/// Lines of a card before "Show all".
const LINES: usize = 10;
/// How often it asks again while the folder is being indexed or its graph is being written.
const AGAIN: Duration = Duration::from_secs(3);

/// The list of the tables.
struct Tables;

impl Kind for Tables {
    const ID: &'static str = "table";
    const COLS: &'static [Col] = &[
        Col::text("name", "Table", 160., 3.),
        Col::number("columns", "Columns", 84.),
        Col::text("refers", "Refers to", 150., 3.),
        Col::number("read", "Read by", 80.),
        Col::number("written", "Written by", 92.),
        Col::text("certain", "Certain", 100., 0.),
        Col::text("place", "Created in", 170., 3.),
    ];
    const EMPTY: &'static str = "No table has this text in its name.";
}

/// The columns of one table.
struct Columns;

impl Kind for Columns {
    const ID: &'static str = "column";
    const COLS: &'static [Col] = &[
        Col::text("name", "Column", 130., 2.),
        Col::text("type", "Type", 104., 1.),
        Col::text("null", "NULL", 74., 0.),
        Col::text("default", "Default", 96., 2.),
        Col::text("key", "Key", 140., 2.),
        Col::text("certain", "Certain", 96., 0.),
        Col::text("more", "Notes", 80., 1.),
        Col::text("place", "Written in", 170., 0.),
    ];
    const EMPTY: &'static str = "No column of this table could be read.";
}

/// How the tables are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    List,
    Diagram,
}

const SHAPES: [(&str, Shape); 2] = [("List", Shape::List), ("Diagram", Shape::Diagram)];

pub struct TablesView {
    state: Entity<AppState>,
    /// The folder of the project that is shown.
    root: String,
    known: Remote<Known>,
    /// Argus answered when it was last looked at.
    up: bool,
    refreshes: u32,
    /// [`Database::id`] of the one that is shown; nothing: the first.
    database: Option<String>,
    /// The table that is open, by its name.
    open: Option<SharedString>,
    shape: Shape,
    /// The diagram shows every table, or one and its neighbours.
    every: bool,
    middle: Option<SharedString>,
    search: Entity<InputState>,
    tables: Entity<TableState<PlainTable<Tables>>>,
    columns: Entity<TableState<PlainTable<Columns>>>,
    /// The names of the lines of `tables`.
    listed: Vec<SharedString>,
    diagram: Entity<DiagramView>,
    /// Cards that show every line.
    unfolded: HashSet<&'static str>,
    _again: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl TablesView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a table"));
        let tables = cx.new(|cx| cache::read_only_table(PlainTable::default(), window, cx).row_selectable(true));
        let columns = cx.new(|cx| cache::read_only_table(PlainTable::default(), window, cx));
        let diagram = cx.new(|_| DiagramView::default());
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.fill(cx);
                }
            }),
            cx.subscribe(&tables, |this, tables, event: &TableEvent, cx| {
                if let TableEvent::SelectRow(row) = event {
                    tables.update(cx, |t, cx| t.clear_selection(cx));
                    this.open(this.listed.get(*row).cloned(), cx);
                }
            }),
            cx.subscribe(&diagram, |this, _, Picked(name): &Picked, cx| {
                this.middle = Some(name.clone());
                this.every = false;
                this.fill(cx);
            }),
        ];
        let mut view = Self {
            state,
            root: String::new(),
            known: Remote::default(),
            up: true,
            refreshes: 0,
            database: None,
            open: None,
            shape: Shape::List,
            every: false,
            middle: None,
            search,
            tables,
            columns,
            listed: Vec::new(),
            diagram,
            unfolded: HashSet::new(),
            _again: Self::ask_again(cx),
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Asks again while the last answer says to wait, as long as the page is shown.
    fn ask_again(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                let alive = this.update(cx, |this, cx| {
                    let waits = this.known.value.as_ref().is_some_and(|k| waits(k.why.as_deref()));
                    let state = this.state.read(cx);
                    let shown = state.main_window_visible
                        && state.place.section == Section::Projects
                        && state.place.project_tab == ProjectTab::Tables;
                    if waits && shown && !this.known.loading {
                        this.reload(cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
    }

    /// Follows the project, ⌘R, and Argus that comes back.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let root = state.current_project().map(|p| p.root.clone()).unwrap_or_default();
        let up = state.is_up() || super::fixtures::enabled();
        let asked = state.refreshes;
        let again = std::mem::replace(&mut self.refreshes, asked) != asked || up && !self.up;
        self.up = up;
        if root != self.root {
            self.root = root;
            self.known.clear();
            (self.database, self.open, self.middle) = (None, None, None);
            self.reload(cx);
        } else if again {
            self.reload(cx);
        }
        cx.notify();
    }

    /// Reads the tables again: the page is shown, or the user asks.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.root.is_empty() {
            return;
        }
        let (client, folder) = (self.state.read(cx).client(), self.root.clone());
        let key = self.root.clone();
        let ask = move || ask_schema(&client, &folder);
        load_bytes(self, cx, key, ask, |this| &mut this.known, Self::fill);
    }

    fn database<'a>(&self, known: &'a Known) -> Option<&'a Database> {
        let chosen = |d: &&Database| Some(d.id()) == self.database;
        known.databases.iter().find(chosen).or(known.databases.first())
    }

    /// Puts the rows of what is shown into the tables and the diagram.
    fn fill(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(known) = self.known.value.clone() else { return };
        let Some(database) = self.database(&known) else { return };
        let at = |name: &Option<SharedString>| {
            let name = name.as_ref()?;
            database.tables.iter().position(|t| t.name.as_str() == name.as_ref())
        };
        let wanted = self.search.read(cx).value().trim().to_lowercase();
        let mut rows = text::table_rows(&known, database);
        rows.retain(|row| row.name.to_lowercase().contains(&wanted));
        self.listed = rows.iter().map(|row| row.name.clone()).collect();
        let rows = rows.into_iter().map(table_cells).collect();
        self.tables.update(cx, |t, cx| PlainTable::set(t, rows, cx));
        if self.open.is_some() && at(&self.open).is_none() {
            self.open = None;
        }
        if let Some(ix) = at(&self.open) {
            let rows = text::column_rows(database, ix).into_iter().map(column_cells).collect();
            self.columns.update(cx, |t, cx| PlainTable::set(t, rows, cx));
        }
        let middle = at(&self.middle).or_else(|| text::busiest(database));
        self.middle = middle.map(|ix| database.tables[ix].name.clone().into());
        let drawing = text::drawing(database, middle.filter(|_| !self.every));
        self.diagram.update(cx, |d, cx| d.show(drawing, cx));
    }

    fn open(&mut self, table: Option<SharedString>, cx: &mut Context<Self>) {
        self.open = table;
        self.unfolded.clear();
        self.fill(cx);
    }

    /// The diagram with a table in the middle.
    fn show_in_diagram(&mut self, table: SharedString, cx: &mut Context<Self>) {
        (self.open, self.middle) = (None, Some(table));
        (self.shape, self.every) = (Shape::Diagram, false);
        self.fill(cx);
    }

    fn choose_database(&mut self, id: String, cx: &mut Context<Self>) {
        self.database = Some(id);
        (self.open, self.middle) = (None, None);
        self.fill(cx);
    }

    // ---------------------------------------------------------------- drawing

    /// Nothing to show: what is missing and what to do.
    fn blank(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let Some(known) = &self.known.value else {
            let again = cx.listener(|this: &mut Self, _, _, cx| this.reload(cx));
            let blank = Blank::of(self.up, self.known.error.as_ref());
            return Some(blank.show("the tables", icons::database(), again, p));
        };
        if let Some(why) = known.why.as_deref() {
            let state = self.state.clone();
            let folders = (why == "unknown_folder").then(|| {
                Button::new("tables-folders")
                    .label("Open Folders")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_section(Section::Folders, cx)))
                    .into_any_element()
            });
            let (title, words) = why_words(why, &known.reason);
            return Some(parts::empty_card(icons::database(), title, words, folders, p));
        }
        let nothing = known.databases.iter().all(|d| d.tables.is_empty()) && text::only_named(known).is_empty();
        nothing.then(|| parts::empty_card(icons::database(), "No tables found", text::NO_TABLE, None, p))
    }

    /// Database, search, and how the tables are shown.
    fn tools(&self, known: &Known, database: &Database, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let name = text::database_name(database);
        let picker = if known.databases.len() > 1 {
            let view = cx.entity();
            let all: Vec<(String, String)> = known
                .databases
                .iter()
                .map(|d| {
                    let tables = widgets::counted(d.tables.len() as i64, "table");
                    (d.id(), format!("{} · {tables}", text::database_name(d)))
                })
                .collect();
            let current = database.id();
            Button::new("tables-database")
                .label(name)
                .tooltip("The databases of this project")
                .dropdown_caret(true)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .dropdown_menu(move |menu, _, _| {
                    all.iter()
                        .fold(menu.scrollable(true).max_h(px(420.)), |menu, (id, name)| {
                            let (view, id) = (view.clone(), id.clone());
                            let item = PopupMenuItem::new(name.clone()).checked(current == id);
                            menu.item(item.on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| this.choose_database(id.clone(), cx));
                            }))
                        })
                })
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::MESSAGE)
                .font_weight(FontWeight::MEDIUM)
                .child(name)
                .into_any_element()
        };
        let view = cx.entity();
        h_flex()
            .w_full()
            .flex_none()
            .gap(theme::MD)
            .child(picker)
            .child(div().flex_1())
            .when(self.shape == Shape::List, |s| {
                s.child(div().w(px(240.)).flex_none().child(search_field(&self.search, p)))
            })
            .child(parts::segmented(
                "tables-shape",
                SHAPES.map(|(label, _)| label.into()).into(),
                SHAPES.iter().position(|(_, shape)| *shape == self.shape),
                move |ix, _, cx| {
                    view.update(cx, |this, cx| {
                        this.shape = SHAPES[ix].1;
                        cx.notify();
                    })
                },
            ))
            .into_any_element()
    }

    /// What can be different from the real database, over the tables.
    fn notes(&self, known: &Known, database: &Database, p: &Palette) -> AnyElement {
        let mut words: Vec<SharedString> = vec![text::source_words(&database.source).into()];
        if !database.unread.is_empty() {
            words.push(text::unread_words(database.unread.len()).into());
        }
        if !known.fresh {
            words.push(text::CHANGED.into());
        }
        if let Some(error) = &self.known.error {
            words.push(format!("Showing the last answer: {error}").into());
        }
        quiet(words.join(" "), p)
    }

    fn list_page(&self, known: &Known, database: &Database, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        fit(
            &self.tables,
            content_width(window, cx),
            rows_that_fit(window, ROW, ABOVE),
            cx,
        );
        let mut page = vec![self.tools(known, database, &p, cx)];
        page.push(facts(database_facts(known, database), &p));
        page.push(self.notes(known, database, &p));
        page.push(
            widgets::pane(&p)
                .w_full()
                .flex_none()
                .pt(theme::XS)
                .child(table_box("tables-more", &self.tables, ROW, cx))
                .into_any_element(),
        );
        page.extend(self.entries(
            "unread",
            "Could not be read",
            text::place_entries(&database.unread, "a statement"),
            cx,
        ));
        page.extend(self.only_named(known, &p, cx));
        sheet("tables-list", page)
    }

    fn only_named(&self, known: &Known, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let named = text::only_named(known).into_iter().map(|(name, uses)| Entry {
            text: name.into(),
            words: widgets::counted(uses.len() as i64, "place"),
            file: uses[0].file.clone(),
            line: uses[0].line,
            table: None,
        });
        let card = self.entries("named", "Named by the code only", named.collect(), cx)?;
        let words = quiet(text::ONLY_NAMED, p);
        Some(
            v_flex()
                .w_full()
                .flex_none()
                .gap(theme::SM)
                .child(card)
                .child(words)
                .into_any_element(),
        )
    }

    fn table_page(
        &self,
        known: &Known,
        database: &Database,
        ix: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette(cx);
        let table = &database.tables[ix];
        fit(&self.columns, content_width(window, cx), usize::MAX, cx);
        let name: SharedString = table.name.clone().into();
        let users = text::users(known, database, table);
        let referring = text::referring_entries(database, ix);
        let keys = text::key_entries(database, ix);
        let refers = text::lines(database).iter().filter(|l| l.from == ix).count();
        let number = |label: &'static str, count: i64| Fact::new(label, widgets::n(count));
        let used = |label: &'static str, writes| {
            let (code, tests) = text::user_counts(&users, writes);
            let note = (tests > 0).then(|| format!("and {}", widgets::counted(tests as i64, "test")));
            number(label, code as i64).note(note.unwrap_or_default())
        };

        let place = text::spot(&table.place.file, table.place.line);
        let shown = name.clone();
        let mut page = vec![
            h_flex()
                .w_full()
                .flex_none()
                .gap(theme::MD)
                .child(
                    quiet_button("tables-back", "All tables", IconName::ChevronLeft)
                        .on_click(cx.listener(|this, _, _, cx| this.open(None, cx))),
                )
                .child(
                    div()
                        .id("table-name")
                        .min_w_0()
                        .truncate()
                        .text_size(theme::HEADING)
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(widgets::wide_tip(name.clone()))
                        .child(name),
                )
                .when(!table.certain, |s| {
                    s.child(
                        div()
                            .id("table-certain")
                            .flex_none()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .tooltip(widgets::wide_tip(text::NOT_CERTAIN))
                            .child(text::certain_words(false)),
                    )
                })
                .child(div().flex_1())
                .child(self.place("table-place", &table.place.file, place, &p))
                .child(
                    Button::new("table-diagram")
                        .label("Show in diagram")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(cx.listener(move |this, _, _, cx| this.show_in_diagram(shown.clone(), cx))),
                )
                .into_any_element(),
            facts(
                vec![
                    number("Columns", table.columns.len() as i64),
                    number("Refers to", refers as i64),
                    number("Referred to by", referring.len() as i64),
                    used("Read by", false),
                    used("Written by", true),
                ],
                &p,
            ),
        ];
        if !table.comment.trim().is_empty() {
            page.push(quiet(table.comment.trim().to_string(), &p));
        }
        page.push(
            widgets::pane(&p)
                .w_full()
                .flex_none()
                .child(widgets::section_header("Columns", None, &p))
                .child(table_box("columns-more", &self.columns, ROW, cx))
                .into_any_element(),
        );
        page.extend(self.entries("keys", "Keys and checks", keys, cx));
        page.extend(self.entries("referring", "Referred to by", referring, cx));
        page.extend(self.entries("types", "Types", text::type_entries(database, table), cx));
        let classes = text::place_entries(&table.models, "a class");
        page.extend(self.entries("classes", "Classes that stand for it", classes, cx));
        page.extend(self.entries("read", "Read by", text::use_entries(&users, false), cx));
        page.extend(self.entries("written", "Written by", text::use_entries(&users, true), cx));
        if users.is_empty() {
            page.push(quiet(text::NO_USE, &p));
        }
        let mut changes = vec![Entry {
            text: "Created".into(),
            file: table.place.file.clone(),
            line: table.place.line,
            ..Entry::default()
        }];
        changes.extend(text::place_entries(&table.changes, "Changed"));
        page.extend(self.entries("changes", "Created and changed", changes, cx));
        sheet("table-page", page)
    }

    /// A card with a line for each fact: what it is, what is said about it, and where it stands.
    fn entries(
        &self,
        id: &'static str,
        title: &'static str,
        entries: Vec<Entry>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if entries.is_empty() {
            return None;
        }
        let p = theme::palette(cx);
        let whole = self.unfolded.contains(id);
        let count = entries.len();
        let shown = if whole || count <= LINES + 2 { count } else { LINES };
        let count_words = div()
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .child(widgets::n(count))
            .into_any_element();
        let lines = entries.iter().take(shown).enumerate().map(|(ix, entry)| {
            let line = h_flex()
                .w_full()
                .min_h(px(34.))
                .gap(theme::MD)
                .px(theme::LG)
                .text_size(theme::MESSAGE)
                .child(self.entry_name((id, ix), entry, &p, cx))
                .child(
                    div()
                        .id((id, ix * 3 + 1))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.dim)
                        .when(!entry.words.is_empty(), |s| {
                            s.tooltip(widgets::wide_tip(entry.words.clone()))
                        })
                        .child(entry.words.clone()),
                )
                .child(self.place((id, ix * 3 + 2), &entry.file, text::spot(&entry.file, entry.line), &p));
            div().w_full().border_t_1().border_color(p.hairline).child(line)
        });
        let card = widgets::pane(&p)
            .w_full()
            .flex_none()
            .child(widgets::section_header(title, Some(count_words), &p))
            .children(lines)
            .when(shown < count || whole && count > LINES + 2, |s| {
                let words = if whole {
                    "Show fewer".into()
                } else {
                    format!("Show all {}", widgets::n(count))
                };
                let toggle = cx.listener(move |this, _, _, cx| {
                    if !this.unfolded.remove(id) {
                        this.unfolded.insert(id);
                    }
                    cx.notify();
                });
                s.child(
                    h_flex().w_full().justify_center().py(theme::XS).child(
                        Button::new((id, usize::MAX))
                            .label(words)
                            .ghost()
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(toggle),
                    ),
                )
            });
        Some(card.into_any_element())
    }

    /// The fact itself; a table in it opens with a click.
    fn entry_name(
        &self,
        (id, ix): (&'static str, usize),
        entry: &Entry,
        p: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = div()
            .id((id, ix * 3))
            .flex_none()
            .max_w(gpui::relative(0.5))
            .truncate()
            .tooltip(widgets::wide_tip(match &entry.table {
                Some(table) => format!("{}\nOpens {table}", entry.text),
                None => entry.text.clone(),
            }))
            .child(entry.text.clone());
        let Some(table) = entry.table.clone() else {
            return name.into_any_element();
        };
        name.cursor_pointer()
            .text_color(p.accent)
            .on_click(cx.listener(move |this, _, _, cx| this.open(Some(table.clone().into()), cx)))
            .into_any_element()
    }

    /// A place in a file, shown in the Finder with a click.
    fn place(&self, id: impl Into<ElementId>, file: &str, words: String, p: &Palette) -> AnyElement {
        place_link(id, (&self.state, &self.root), file, words, p)
    }

    fn diagram_page(&self, known: &Known, database: &Database, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let tables = database.tables.len();
        let middle = self.middle.clone().unwrap_or_default();
        let view = cx.entity();
        let open = middle.clone();
        let zoom = |id: &'static str, icon: Icon, words: &'static str, by: f32| {
            let diagram = self.diagram.clone();
            parts::icon_button(id, icon, words).on_click(move |_, _, cx| diagram.update(cx, |d, cx| d.zoom(by, cx)))
        };
        let all = self.diagram.clone();
        let bar = h_flex()
            .w_full()
            .flex_none()
            .gap(theme::MD)
            .child(parts::segmented(
                "diagram-tables",
                vec!["One table".into(), format!("All {}", widgets::n(tables)).into()],
                Some(usize::from(self.every)),
                move |ix, _, cx| {
                    view.update(cx, |this, cx| {
                        this.every = ix == 1;
                        this.fill(cx);
                    })
                },
            ))
            .when(!self.every && !middle.is_empty(), |s| {
                s.child(
                    quiet_button("diagram-open", format!("Open {middle}"), IconName::ChevronRight)
                        .on_click(cx.listener(move |this, _, _, cx| this.open(Some(open.clone()), cx))),
                )
            })
            .child(div().flex_1())
            .child(legend(&p))
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(zoom(
                        "diagram-smaller",
                        Icon::new(IconName::Minus),
                        "Smaller",
                        1. / 1.25,
                    ))
                    .child(zoom("diagram-larger", icons::plus(), "Larger", 1.25))
                    .child(
                        parts::icon_button("diagram-fit", Icon::new(IconName::Maximize), "Show all of it")
                            .on_click(move |_, _, cx| all.update(cx, |d, cx| d.fit(cx))),
                    ),
            );
        v_flex()
            .size_full()
            .px(theme::XXL)
            .pb(theme::LG)
            .gap(theme::MD)
            .child(self.tools(known, database, &p, cx))
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded(theme::RADIUS_CARD)
                    .border_1()
                    .border_color(p.hairline)
                    .bg(p.window)
                    .overflow_hidden()
                    .child(self.diagram.clone()),
            )
            .child(quiet(
                "Drag to move, scroll to zoom. Click a table to see it with its neighbours.",
                &p,
            ))
            .into_any_element()
    }
}

/// The answer says to wait.
fn waits(why: Option<&str>) -> bool {
    matches!(why, Some("indexing" | "busy"))
}

/// Why there are no tables: a title, and the reason the daemon gives.
fn why_words(why: &str, reason: &str) -> (&'static str, String) {
    let title = match why {
        "unknown_folder" => "Argus has no graph of this folder",
        "gone" => "This folder is gone",
        "indexing" => "This folder is being read",
        "busy" => "The graph is being written",
        _ => "The tables could not be read",
    };
    let next = if waits(Some(why)) {
        " This page looks again by itself."
    } else {
        ""
    };
    (title, format!("{reason}{next}"))
}

fn table_cells(row: text::TableRow) -> Vec<Cell> {
    let certain = Cell::from(text::certain_words(row.certain));
    vec![
        row.name.into(),
        widgets::n(row.columns as i64).into(),
        row.refers.into(),
        widgets::n(row.read as i64).into(),
        widgets::n(row.written as i64).into(),
        if row.certain {
            certain.quiet()
        } else {
            certain.tip(text::NOT_CERTAIN)
        },
        Cell::place(row.place),
    ]
}

fn column_cells(row: text::ColumnRow) -> Vec<Cell> {
    let certain = Cell::from(text::certain_words(row.certain));
    vec![
        row.name.into(),
        row.data_type.into(),
        row.null.into(),
        row.default.into(),
        row.key.into(),
        if row.certain {
            certain.quiet()
        } else {
            certain.tip(text::NOT_CERTAIN)
        },
        row.more.into(),
        Cell::place(row.line).tip(row.place),
    ]
}

fn database_facts(known: &Known, database: &Database) -> Vec<Fact> {
    let lines = text::lines(database);
    let guessed = lines.iter().filter(|l| l.guessed).count() as i64;
    let tables = database.tables.len() as i64;
    let unsure = database.tables.iter().filter(|t| !t.certain).count() as i64;
    let unused = database
        .tables
        .iter()
        .filter(|t| text::users(known, database, t).is_empty())
        .count() as i64;
    let columns: usize = database.tables.iter().map(|t| t.columns.len()).sum();
    vec![
        Fact::new("Tables", widgets::n(tables)).note(match unsure {
            0 => "all certain".to_string(),
            some => format!("{} not certain", widgets::n(some)),
        }),
        Fact::new("Columns", widgets::n(columns as i64)),
        Fact::new("Foreign keys", widgets::n(lines.len() as i64)).note(match guessed {
            0 => String::new(),
            some => format!("{} guessed", widgets::n(some)),
        }),
        Fact::new("Used by code", widgets::n(tables - unused)).note(match unused {
            0 => String::new(),
            some => format!("{} with no use found", widgets::n(some)),
        }),
    ]
}

/// What a solid and a dashed line mean.
fn legend(p: &Palette) -> AnyElement {
    let sample = |dashed: bool| {
        let line = div().w(px(26.)).h(px(1.)).flex_none().border_t_1().border_color(p.dim);
        if dashed { line.border_dashed() } else { line }
    };
    h_flex()
        .flex_none()
        .gap(theme::SM)
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(sample(false))
        .child("declared")
        .child(sample(true))
        .child("guessed")
        .into_any_element()
}

/// Quiet words in a line of a page.
pub(super) fn quiet(words: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(words.into())
        .into_any_element()
}

pub(super) fn quiet_button(id: &'static str, label: impl Into<SharedString>, icon: IconName) -> Button {
    Button::new(id)
        .icon(icon)
        .label(label)
        .ghost()
        .small()
        .rounded(theme::RADIUS_BUTTON)
}

pub(super) fn search_field(input: &Entity<InputState>, p: &Palette) -> Input {
    const ICON: Pixels = px(14.);
    Input::new(input)
        .small()
        .cleanable(true)
        .prefix(icons::search().size(ICON).text_color(p.dim))
}

/// `file:line` of a project, shown in the Finder with a click. Nothing without a file.
pub(super) fn place_link(
    id: impl Into<ElementId>,
    (state, root): (&Entity<AppState>, &str),
    file: &str,
    words: String,
    p: &Palette,
) -> AnyElement {
    if file.is_empty() {
        return div().into_any_element();
    }
    let (state, root, file) = (state.clone(), root.to_string(), file.to_string());
    let ink = p.ink;
    div()
        .id(id)
        .flex_none()
        .max_w(gpui::relative(0.45))
        .truncate()
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .cursor_pointer()
        .hover(move |s| s.text_color(ink))
        .tooltip(widgets::wide_tip(format!("{words}\nShow in Finder")))
        .child(words)
        .on_click(move |_, _, cx| widgets::reveal(&state, &root, &file, cx))
        .into_any_element()
}

impl Render for TablesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if let Some(blank) = self.blank(&p, cx) {
            return blank;
        }
        let Some(known) = self.known.value.clone() else {
            return div().into_any_element();
        };
        let Some(database) = self.database(&known) else {
            let mut page = vec![quiet(text::NO_TABLE, &p)];
            page.extend(self.only_named(&known, &p, cx));
            return sheet("tables-named", page);
        };
        let open = self.open.as_ref();
        let open = open.and_then(|name| database.tables.iter().position(|t| t.name.as_str() == name.as_ref()));
        match (open, self.shape) {
            (Some(ix), _) => self.table_page(&known, database, ix, window, cx),
            (None, Shape::List) => self.list_page(&known, database, window, cx),
            (None, Shape::Diagram) => self.diagram_page(&known, database, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::projects::tables_text::tests::shop;

    #[test]
    fn every_column_has_a_cell() {
        let known = shop();
        let database = &known.databases[0];
        let tables: Vec<Vec<Cell>> = text::table_rows(&known, database)
            .into_iter()
            .map(table_cells)
            .collect();
        assert!(tables.iter().all(|row| row.len() == Tables::COLS.len()));
        // What is not certain says so in words, and why at the mouse.
        assert_eq!(tables[1][5].text, "Not certain");
        assert_eq!(tables[1][5].tip.as_deref(), Some(text::NOT_CERTAIN));
        let columns: Vec<Vec<Cell>> = text::column_rows(database, 0).into_iter().map(column_cells).collect();
        assert!(columns.iter().all(|row| row.len() == Columns::COLS.len()));
        assert_eq!(
            (columns[0][7].text.as_ref(), columns[0][7].tip.as_deref()),
            ("line 4", Some("db/migrations/001.sql:4"))
        );
    }

    /// The window at first is 1180 px wide, of which the sidebar and the sides of the page take 272.
    #[test]
    fn the_tables_fit_the_window_at_first() {
        let width = |cols: &[Col]| cols.iter().map(|c| c.width).sum::<f32>();
        for cols in [Tables::COLS, Columns::COLS] {
            assert!(width(cols) <= 1180. - 272. - 18., "{}", width(cols));
        }
    }

    #[test]
    fn the_page_waits_only_for_what_passes() {
        assert!(waits(Some("indexing")) && waits(Some("busy")));
        assert!(!waits(Some("unknown_folder")) && !waits(Some("failed")) && !waits(None));
        assert_eq!(
            why_words("busy", "It is written.").1,
            "It is written. This page looks again by itself."
        );
        assert_eq!(
            why_words("unknown_folder", "Add the folder to have it indexed."),
            (
                "Argus has no graph of this folder",
                "Add the folder to have it indexed.".into()
            )
        );
        assert_eq!(why_words("failed", "A broken file.").1, "A broken file.");
        assert_eq!(why_words("gone", "It was moved.").0, "This folder is gone");
    }
}

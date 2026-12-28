//! The Flame graph page of a project: its recorded profiles, one of them as a flame graph, and the
//! functions with the most time of their own.
//!
//! Argus starts no profiler. A profile is recorded with a tool of its language and its file is imported
//! here. The words are in `profile_text.rs`, the graph in `flame_view.rs`.

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::table::{TableEvent, TableState};
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::json;

use super::blank::Blank;
use super::data::{Remote, delete, load, post_slow};
use super::flame::{Tree, Whose};
use super::flame_view::{FlameView, Zoomed};
use super::plain_table::{Cell, Kind, PlainTable};
use super::profile_text::{self as text, Step, Weights};
use super::tables::{place_link, quiet, search_field};
use crate::api::profiles::{
    self, Calls, Deleted, Hot, Imported, ProfileHead, ProfilesResponse, calls_path, hot_path, profile_path,
    profiles_path,
};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::rules::ROW;
use crate::ui::sheet::{Col, Fact, Pair, facts, fit, fold, rows_that_fit, sheet, table_box};
use crate::ui::widgets::{self, Tone};
use crate::ui::{cache, icons, parts, prompts};

/// What the page has over the list of functions.
const ABOVE: f32 = 420.;
/// What the graph and the list need to stand next to each other.
const GRAPH_WIDTH: f32 = 620.;
const LIST_WIDTH: f32 = 400.;
/// Room between the edge of the card and the graph in it.
const INSET: Pixels = px(12.);

/// The functions with the most time of their own.
struct Functions;

impl Kind for Functions {
    const ID: &'static str = "function";
    const COLS: &'static [Col] = &[
        Col::text("name", "Function", 130., 2.),
        Col::number("time", "Own time", 78.),
        Col::text("change", "Since then", 102., 0.),
        Col::text("place", "Where", 110., 2.),
    ];
    const EMPTY: &'static str = "No function of this project was found in the profile.";
}

/// What became of the calls that arrived.
enum Drawn {
    Waiting,
    /// They do not fit together.
    Broken,
    Ready,
}

pub struct ProfilesView {
    state: Entity<AppState>,
    root: String,
    up: bool,
    refreshes: u32,
    list: Remote<ProfilesResponse>,
    /// The id of the profile that is shown.
    chosen: Option<String>,
    calls: Remote<Calls>,
    hot: Remote<Hot>,
    drawn: Drawn,
    flame: Entity<FlameView>,
    search: Entity<InputState>,
    functions: Entity<TableState<PlainTable<Functions>>>,
    /// An import or a deletion is under way.
    busy: bool,
    /// The text for Codex is shown.
    text_open: bool,
    _tree: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ProfilesView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a function"));
        let functions = cx.new(|cx| cache::read_only_table(PlainTable::default(), window, cx).row_selectable(true));
        let flame = cx.new(|_| FlameView::default());
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.subscribe(&flame, |_, _, _: &Zoomed, cx| cx.notify()),
            cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let wanted = search.read(cx).value();
                    this.flame.update(cx, |f, cx| f.find(&wanted, cx));
                    cx.notify();
                }
            }),
            cx.subscribe_in(&functions, window, |this, functions, event: &TableEvent, window, cx| {
                if let TableEvent::SelectRow(row) = event {
                    functions.update(cx, |t, cx| t.clear_selection(cx));
                    this.mark(*row, window, cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            root: String::new(),
            up: true,
            refreshes: 0,
            list: Remote::default(),
            chosen: None,
            calls: Remote::default(),
            hot: Remote::default(),
            drawn: Drawn::Waiting,
            flame,
            search,
            functions,
            busy: false,
            text_open: false,
            _tree: Task::ready(()),
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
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
            self.list.clear();
            self.choose(None, cx);
            self.reload(cx);
        } else if again {
            self.reload(cx);
        }
        cx.notify();
    }

    /// Reads the list and what is shown again: the page is shown, or the user asks.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.root.is_empty() {
            return;
        }
        let (client, path) = (self.state.read(cx).client(), profiles_path(&self.root));
        load(self, cx, client, path, |this| &mut this.list, Self::listed);
        self.read_chosen(cx);
    }

    /// The list is there: the chosen profile, else the newest one.
    fn listed(&mut self, cx: &mut Context<Self>) {
        let Some(list) = self.list.value.clone() else { return };
        let is_there = list.profiles.iter().any(|p| Some(&p.id) == self.chosen.as_ref());
        if !is_there {
            self.choose(list.profiles.first().map(|p| p.id.clone()), cx);
        }
    }

    fn choose(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.chosen = id;
        self.calls.clear();
        self.hot.clear();
        self.drawn = Drawn::Waiting;
        self._tree = Task::ready(());
        self.flame.update(cx, |f, cx| f.show(None, Weights::default(), cx));
        self.read_chosen(cx);
        cx.notify();
    }

    fn read_chosen(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.chosen.clone() else { return };
        let client = self.state.read(cx).client();
        let (calls, hot) = (calls_path(&id, &self.root), hot_path(&id, &self.root));
        load(self, cx, client.clone(), calls, |this| &mut this.calls, Self::prepare);
        load(self, cx, client, hot, |this| &mut this.hot, |_, _| {});
    }

    /// Makes the tree off the main thread, and shows it.
    fn prepare(&mut self, cx: &mut Context<Self>) {
        let Some(calls) = self.calls.value.clone() else { return };
        let weights = Weights::from(&calls.profile);
        let rows = function_rows(&calls, &weights);
        self.functions.update(cx, |t, cx| PlainTable::set(t, rows, cx));
        let tree = cx.background_spawn(async move { Tree::new(&calls).map(Arc::new) });
        self._tree = cx.spawn(async move |this, cx| {
            let tree = tree.await;
            this.update(cx, |this, cx| {
                this.drawn = if tree.is_some() { Drawn::Ready } else { Drawn::Broken };
                let wanted = this.search.read(cx).value();
                this.flame.update(cx, |f, cx| {
                    f.show(tree, weights, cx);
                    f.find(&wanted, cx);
                });
                cx.notify();
            })
            .ok();
        });
    }

    /// Marks a function of the list in the graph, by searching for its name.
    fn mark(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(calls) = &self.calls.value else { return };
        let Some(symbol) = calls.symbols.get(row) else { return };
        let name = symbol.name.clone();
        self.search.update(cx, |s, cx| s.set_value(name.clone(), window, cx));
        self.flame.update(cx, |f, cx| f.find(&name, cx));
        cx.notify();
    }

    fn say(&self, words: impl Into<SharedString>, tone: Tone, cx: &mut Context<Self>) {
        let words = words.into();
        self.state.update(cx, |s, cx| s.say(words, tone, cx));
    }

    /// Asks for a file and imports it into this project.
    fn import(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.root.is_empty() {
            return;
        }
        self.busy = true;
        cx.notify();
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        let (client, root) = (self.state.read(cx).client(), self.root.clone());
        cx.spawn(async move |this, cx| {
            let file = match asked.await {
                Ok(Ok(files)) => Ok(files.and_then(|files| files.into_iter().next())),
                Ok(Err(error)) => Err(error.to_string()),
                // The dialog is gone without an answer.
                Err(_) => Ok(None),
            };
            let answer = match file {
                Ok(None) => None,
                Err(error) => Some(Err(error)),
                Ok(Some(file)) => {
                    let body = json!({ "path": file.to_string_lossy(), "repo": root });
                    let sent = cx.background_spawn(async move {
                        post_slow::<Imported>(&client, profiles::IMPORT, &body).map_err(|e| e.to_string())
                    });
                    Some(sent.await)
                }
            };
            this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
                match answer {
                    None => {}
                    Some(Err(error)) => this.say(format!("Not imported: {error}"), Tone::Bad, cx),
                    Some(Ok(answer)) => {
                        this.say(imported_words(&answer), Tone::Ok, cx);
                        // Another project may be shown by now.
                        if this.root == root {
                            this.choose(Some(answer.profile.id.clone()), cx);
                            this.reload(cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.shown().cloned() else { return };
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, id) = (view.clone(), profile.id.clone());
            alert
                .title("Delete profile")
                .description("Argus forgets what it read. The file the profile came from stays where it is.")
                .child(div().child(profile.title.clone()))
                .show_cancel(true)
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| this.delete(id.clone(), cx)).ok();
                    true
                })
        });
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.busy = true;
        let client = self.state.read(cx).client();
        let sent = cx.background_spawn(async move {
            let answer = delete(&client, &profile_path(&id)).map_err(|e| e.to_string())?;
            Ok::<_, String>(crate::api::models::from_value::<Deleted>(&answer))
        });
        cx.spawn(async move |this, cx| {
            let answer = sent.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match answer {
                    Err(error) => this.say(format!("Not deleted: {error}"), Tone::Bad, cx),
                    Ok(answer) => {
                        let words = if answer.deleted {
                            "The profile is deleted."
                        } else {
                            "It was deleted before."
                        };
                        this.say(words, Tone::Ok, cx);
                        this.choose(None, cx);
                        this.reload(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What the list says of the chosen profile.
    fn shown(&self) -> Option<&ProfileHead> {
        let list = self.list.value.as_ref()?;
        list.profiles.iter().find(|p| Some(&p.id) == self.chosen.as_ref())
    }

    // ---------------------------------------------------------------- drawing

    fn import_button(&self, primary: bool, cx: &Context<Self>) -> AnyElement {
        Button::new("profile-import")
            .label("Import a file…")
            .when(primary, |b| b.primary())
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip("A profile you recorded: its file is read, not copied")
            .loading(self.busy)
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, _, cx| this.import(cx)))
            .into_any_element()
    }

    /// No profile yet: how to record one.
    fn empty_page(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let intro = v_flex()
            .w_full()
            .flex_none()
            .gap(theme::SM)
            .child(
                div()
                    .text_size(theme::HEADING)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("No profile of this project yet"),
            )
            .child(div().text_size(theme::MESSAGE).text_color(p.dim).child(
                "A flame graph shows where the time of a run went. Record a run with a profiler of your language \
                     in the folder of the project, then import the file. Argus starts no profiler itself.",
            ))
            .child(h_flex().pt(theme::XS).child(self.import_button(true, cx)));
        let recipes = text::RECIPES
            .iter()
            .enumerate()
            .map(|(ix, (language, command, result))| {
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(theme::LG)
                    .px(theme::LG)
                    .py(theme::MD)
                    .text_size(theme::MESSAGE)
                    .child(
                        div()
                            .w(px(90.))
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .child(*language),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(widgets::mono(*command, cx))
                            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(*result)),
                    )
                    .child(prompts::copy_chip(("recipe", ix), command))
                    .into_any_element()
            });
        let more = quiet(
            "Argus reads files of pprof, V8 (.cpuprofile), speedscope, the Firefox Profiler (samply) and folded \
             stacks, up to 64 MB.",
            p,
        );
        sheet(
            "profiles-empty",
            vec![
                intro.into_any_element(),
                parts::card_rows(recipes.collect(), p).into_any_element(),
                more,
            ],
        )
    }

    fn tools(&self, list: &ProfilesResponse, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let view = cx.entity();
        let now = widgets::unix_now();
        let all: Vec<(String, SharedString)> = list
            .profiles
            .iter()
            .map(|profile| {
                let when = widgets::when_short(profile.recorded_at.unwrap_or_default() / 1000, now);
                (profile.id.clone(), format!("{} · {when}", profile.title).into())
            })
            .collect();
        let current = self.chosen.clone();
        let title = self.shown().map(|profile| profile.title.clone()).unwrap_or_default();
        let menu_view = cx.weak_entity();
        h_flex()
            .w_full()
            .flex_none()
            .gap(theme::MD)
            .child(
                Button::new("profile-picker")
                    .label(title)
                    .tooltip("The recorded profiles of this project")
                    .dropdown_caret(true)
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .dropdown_menu(move |menu, _, _| {
                        all.iter()
                            .fold(menu.scrollable(true).max_h(px(420.)), |menu, (id, name)| {
                                let (view, id) = (view.clone(), id.clone());
                                let item = PopupMenuItem::new(name.clone()).checked(current.as_ref() == Some(&id));
                                menu.item(item.on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.choose(Some(id.clone()), cx));
                                }))
                            })
                    }),
            )
            .child(div().flex_1())
            .child(div().w(px(240.)).flex_none().child(search_field(&self.search, p)))
            .child(self.import_button(false, cx))
            .child(
                parts::icon_button("profile-menu", icons::more(), "More").dropdown_menu(move |menu, _, _| {
                    let view = menu_view.clone();
                    menu.item(
                        PopupMenuItem::new("Delete this profile…").on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.confirm_delete(window, cx)).ok();
                        }),
                    )
                }),
            )
            .into_any_element()
    }

    /// The way from the whole to the call that fills the width; each step leads back.
    fn way(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let flame = self.flame.read(cx);
        let (Some(tree), zoom) = (flame.tree(), flame.picture().zoom) else {
            return div().into_any_element();
        };
        let way = tree.way(zoom);
        let steps = text::steps(&way);
        let count = steps.len();
        let mut line = h_flex().flex_1().min_w_0().overflow_hidden().gap(theme::XS);
        for (ix, step) in steps.into_iter().enumerate() {
            if ix > 0 {
                line = line.child(
                    icons::dense::chevron_right()
                        .size(px(11.))
                        .flex_none()
                        .text_color(p.dim),
                );
            }
            let is_last = ix + 1 == count;
            line = line.child(match step {
                Step::Between(calls) => div()
                    .flex_none()
                    .text_color(p.dim)
                    .child(format!("{calls} calls"))
                    .into_any_element(),
                Step::Call(call) => {
                    let name: SharedString = if call == 0 {
                        "All".into()
                    } else {
                        tree.function(call).name.clone()
                    };
                    let (flame, ink) = (self.flame.clone(), p.ink);
                    div()
                        .id(("way", ix))
                        .max_w(px(260.))
                        .truncate()
                        .tooltip(widgets::wide_tip(name.clone()))
                        .child(name)
                        .when(is_last, |s| s.flex_none().font_weight(FontWeight::MEDIUM))
                        .when(!is_last, |s| {
                            s.text_color(p.dim)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(ink))
                                .on_click(move |_, _, cx| flame.update(cx, |f, cx| f.zoom(call, cx)))
                        })
                        .into_any_element()
                }
            });
        }
        let function = tree.function(zoom);
        let place = super::tables_text::spot(&function.path, function.line);
        // Only the project's own files are in its folder.
        let file = if function.whose == Whose::Own {
            function.path.as_ref()
        } else {
            ""
        };
        h_flex()
            .w_full()
            .min_h(px(26.))
            .gap(theme::LG)
            .text_size(theme::CAPTION)
            .child(line)
            .child(place_link("way-place", (&self.state, &self.root), file, place, p))
            .into_any_element()
    }

    /// The card with the graph.
    fn graph(&self, width: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let inner = width - f32::from(INSET) * 2. - 2.;
        self.flame.update(cx, |f, cx| f.set_width(inner, cx));
        let body = match self.drawn {
            Drawn::Ready => v_flex()
                .w_full()
                .px(INSET)
                .pb(theme::MD)
                .gap(theme::SM)
                .child(self.way(p, cx))
                .child(self.flame.clone())
                .child(self.under(p, cx))
                .into_any_element(),
            Drawn::Broken => graph_note(
                "The calls of this profile do not fit together, so there is no graph.",
                p,
            ),
            Drawn::Waiting => graph_note(
                match &self.calls.error {
                    Some(error) => format!("The calls of this profile did not load. {error}"),
                    None => "Reading the calls…".into(),
                },
                p,
            ),
        };
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Flame graph", Some(legend(p)), p))
            .child(body)
            .into_any_element()
    }

    /// What the search found, and what is too narrow to see.
    fn under(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let flame = self.flame.read(cx);
        let mut words: Vec<String> = flame.found().map(text::found_words).into_iter().collect();
        words.extend(text::small_words(flame.picture().small));
        if words.is_empty() {
            words.push("Click a call to see what is under it.".into());
        }
        quiet(words.join(" "), p)
    }

    fn functions(&self, width: f32, window: &Window, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        fit(&self.functions, width, rows_that_fit(window, ROW, ABOVE), cx);
        widgets::pane(p)
            .w_full()
            .flex_none()
            .child(widgets::section_header("Functions with the most own time", None, p))
            .child(table_box("functions-more", &self.functions, ROW, cx))
            .child(div().px(theme::LG).pb(theme::MD).child(quiet(
                "Functions of this project. Own time is that of their own lines and of the libraries they call.",
                p,
            )))
            .into_any_element()
    }

    /// The very text Codex gets, folded away.
    fn codex(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let hot = self.hot.value.as_ref()?;
        let toggle = cx.listener(|this, _, _, cx| {
            this.text_open = !this.text_open;
            cx.notify();
        });
        let card = widgets::pane(p).w_full().flex_none().child(
            fold(
                "profile-text",
                self.text_open,
                "What Codex gets of it",
                "The text, and whether it is sent",
                p,
            )
            .on_click(toggle),
        );
        let body = self.text_open.then(|| {
            v_flex()
                .w_full()
                .px(theme::LG)
                .pb(theme::LG)
                .gap(theme::SM)
                .child(quiet(text::hot_words(hot), p))
                .children(hot.text.as_ref().map(|text| prompts::pre_block(text, p, cx)))
        });
        Some(card.children(body).into_any_element())
    }
}

fn graph_note(words: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .px(theme::LG)
        .pb(theme::LG)
        .child(quiet(words, p))
        .into_any_element()
}

/// Whose code the colours are.
fn legend(p: &Palette) -> AnyElement {
    let sample = |color| div().size(px(10.)).flex_none().rounded(px(2.)).bg(color);
    h_flex()
        .flex_none()
        .gap(theme::SM)
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(sample(gpui::Hsla { a: 0.24, ..p.accent }))
        .child(Whose::Own.words())
        .child(sample(p.sidebar_active))
        .child(Whose::Library.words())
        .into_any_element()
}

/// The functions of a profile as the rows of their list, the heaviest first.
fn function_rows(calls: &Calls, weights: &Weights) -> Vec<Vec<Cell>> {
    calls
        .symbols
        .iter()
        .map(|symbol| {
            let place = text::symbol_place(symbol);
            vec![
                Cell::from(symbol.name.clone()).tip(text::symbol_tip(symbol, weights)),
                weights.share(symbol.here).into(),
                Cell::from(text::change_words(&symbol.change, calls.compared)).quiet(),
                Cell::place(place),
            ]
        })
        .collect()
}

fn imported_words(answer: &Imported) -> String {
    let imported = format!("Imported {}.", answer.profile.title);
    match answer.dropped {
        0 => imported,
        1 => format!("{imported} The oldest one gave way."),
        some => format!("{imported} The {some} oldest ones gave way."),
    }
}

fn profile_facts(head: &ProfileHead, now: i64) -> Vec<Fact> {
    let weights = Weights::from(head);
    let recorded = head.recorded_at.unwrap_or_default() / 1000;
    let mut all = vec![
        Fact::new("Recorded", widgets::when_short(recorded, now)).note(if head.time_of_file {
            "the date of its file"
        } else {
            ""
        }),
    ];
    if head.unit != "samples" {
        all.push(Fact::new("Measured", weights.amount(head.total)));
    }
    let counted = if head.sampled { "Samples" } else { "Stretches of time" };
    all.push(Fact::new(counted, widgets::n(head.samples)));
    all.push(Fact::new("Code of this project", text::percent(head.own_share)).note("with what it calls"));
    all.push(match head.tied_share {
        Some(tied) => Fact::new("Found in the code", text::percent(tied)).note("of that, tied to a function"),
        None => Fact::new("Found in the code", widgets::UNKNOWN),
    });
    all
}

impl Render for ProfilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(list) = self.list.value.clone() else {
            let again = cx.listener(|this: &mut Self, _, _, cx| this.reload(cx));
            return Blank::of(self.up, self.list.error.as_ref()).show("the profiles", icons::flame(), again, &p);
        };
        if list.profiles.is_empty() {
            return self.empty_page(&p, cx);
        }
        let mut page = vec![self.tools(&list, &p, cx)];
        if let Some(head) = self.shown() {
            page.push(facts(profile_facts(head, widgets::unix_now()), &p));
            let mut words = head.notes.clone();
            words.extend(
                self.list
                    .error
                    .as_ref()
                    .map(|e| format!("Showing the last answer: {e}")),
            );
            if !words.is_empty() {
                page.push(quiet(words.join(" "), &p));
            }
        }
        let pair = Pair::new(GRAPH_WIDTH, LIST_WIDTH, window, cx);
        let graph = self.graph(pair.first(), &p, cx);
        let functions = self.functions(pair.second(), window, &p, cx);
        page.push(pair.show(graph, functions));
        page.extend(self.codex(&p, cx));
        sheet("profiles", page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn a_function_has_a_cell_for_each_column() {
        let calls: Calls = from_value(&json!({
            "compared": true,
            "profile": {"total": 200.0, "unit": "samples"},
            "symbols": [{"name": "total", "path": "shop/prices.py", "start_line": 6, "end_line": 10, "change": "changed",
                         "here": 50.0}]}));
        let rows = function_rows(&calls, &Weights::from(&calls.profile));
        let words: Vec<&str> = rows[0].iter().map(|c| c.text.as_ref()).collect();
        assert_eq!(words, ["total", "25%", "Changed", "shop/prices.py:6-10"]);
        assert_eq!(words.len(), Functions::COLS.len());
    }

    #[test]
    fn an_import_says_what_gave_way() {
        let of = |dropped| imported_words(&from_value(&json!({"profile": {"title": "run"}, "dropped": dropped})));
        assert_eq!(of(0), "Imported run.");
        assert_eq!(of(1), "Imported run. The oldest one gave way.");
        assert_eq!(of(3), "Imported run. The 3 oldest ones gave way.");
    }

    #[test]
    fn the_numbers_follow_what_was_measured() {
        let of = |head: serde_json::Value| profile_facts(&from_value(&head), 0).len();
        // Samples are not said twice.
        assert_eq!(of(json!({"unit": "samples", "sampled": true})), 4);
        assert_eq!(of(json!({"unit": "nanoseconds", "total": 1e9})), 5);
    }
}

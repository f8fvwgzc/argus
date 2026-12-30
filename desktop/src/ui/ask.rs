//! "Ask the code", a tab of the ⌘K panel: a question about a folder's code, answered from the code
//! graph of the daemon. No model is asked, and only the fixed forms are understood.
//!
//! How sure an answer is stands beside every group as a plain word, and a fact that was derived
//! opens to the steps it was derived from. What is typed is never logged.

use std::collections::HashSet;
use std::ops::Range;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ListAlignment, ListState, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, list, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::InputState;
use gpui_component::menu::DropdownMenu as _;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::chat::busy_dots;
use super::overlay::ButtonHeights as _;
use super::projects::style;
use super::prompts::rich_text;
use super::widgets::{self, wide_tip};
use super::{icons, parts};
use crate::api::ask::{self, Answer, Candidate, Certainty, Forms};
use crate::api::models::Repo;
use crate::api::{ApiError, OLDER_ENGINE};
use crate::state::{AppState, Rail};
use crate::theme::{self, Palette};

/// The least height of a line that can be chosen.
const ROW: f32 = 30.;
/// Characters of a folder's name in its button.
const NAME: usize = 24;

/// The user wants to see the folders Argus has read.
pub struct OpenFolders;

/// A line of the tab; the numbers point into the answer or into the forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// What can be asked here.
    Intro,
    /// How the question was read, and the answer in a sentence.
    Answer,
    /// Why there is no answer.
    Reason,
    Heading(&'static str),
    Group(usize),
    Row(usize, usize),
    /// A step of an opened row.
    Step(usize, usize, usize),
    /// How many rows of a group are not listed.
    More(usize),
    Candidate(usize),
    /// Two forms beside each other.
    Forms(usize),
    Note(usize),
    /// What the answer was read from.
    Source,
}

/// What the arrow keys go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Row(usize, usize),
    Candidate(usize),
    Form(usize),
}

/// Why nothing can be shown.
#[derive(Debug, Clone, PartialEq)]
enum Trouble {
    /// The daemon is of a version without questions.
    Older,
    Failed(SharedString),
}

/// What came back for a question, and the folder it is about.
struct Found {
    repo: SharedString,
    question: String,
    answer: Answer,
}

/// The tab.
pub struct AskView {
    state: Entity<AppState>,
    /// The field of the panel.
    input: Entity<InputState>,
    /// The folder that is asked about.
    repo: Option<SharedString>,
    forms: Vec<String>,
    found: Option<Found>,
    trouble: Option<Trouble>,
    lines: Vec<Line>,
    list: ListState,
    /// Rows whose steps are shown.
    open: HashSet<(usize, usize)>,
    selected: Option<Choice>,
    /// The question that is being answered.
    asking: Option<Task<()>>,
    loading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenFolders> for AskView {}

impl AskView {
    pub fn new(state: Entity<AppState>, input: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this: &mut Self, _, cx| {
            this.follow(cx);
            cx.notify();
        })];
        Self {
            state,
            input,
            repo: None,
            forms: Vec::new(),
            found: None,
            trouble: None,
            lines: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            open: HashSet::new(),
            selected: None,
            asking: None,
            loading: None,
            _subscriptions: subscriptions,
        }
    }

    /// The panel was opened: starts over, with the folder of the page that is open.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.clear();
        self.repo = self.folder_to_ask(true, cx);
        self.lay_out(cx);
    }

    /// The tab is shown.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.follow(cx);
        if self.forms.is_empty() {
            self.load_forms(cx);
        }
    }

    /// What stands in the field has changed. An answer stays until there is a new one, or nothing is
    /// left of its question.
    pub fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        self.selected = None;
        if text.trim().is_empty() {
            self.clear();
            self.lay_out(cx);
        }
        cx.notify();
    }

    /// Return: what the arrow keys chose, else the question in the field.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(choice) = self.selected {
            return self.choose(choice, window, cx);
        }
        let question = self.input.read(cx).value().trim().to_string();
        if !question.is_empty() {
            self.ask(question, None, cx);
        }
    }

    /// The arrow keys.
    pub fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let all = choices(&self.lines, self.forms_shown().len());
        if all.is_empty() || self.trouble.is_some() {
            return;
        }
        let n = all.len();
        let next = match self.selected.and_then(|s| all.iter().position(|c| *c == s)) {
            Some(at) => (at + if down { 1 } else { n - 1 }) % n,
            None if down => 0,
            None => n - 1,
        };
        self.selected = Some(all[next]);
        let line = match all[next] {
            Choice::Row(group, row) => Line::Row(group, row),
            Choice::Candidate(ix) => Line::Candidate(ix),
            Choice::Form(ix) => Line::Forms(ix / 2),
        };
        if let Some(at) = self.lines.iter().position(|l| *l == line) {
            self.list.scroll_to_reveal_item(at);
        }
        cx.notify();
    }

    fn clear(&mut self) {
        self.found = None;
        self.asking = None;
        self.selected = None;
        self.open.clear();
        if self.trouble != Some(Trouble::Older) {
            self.trouble = None;
        }
    }

    /// The forms of the last refusal, else those of the daemon.
    fn forms_shown(&self) -> &[String] {
        match &self.found {
            Some(found) if !found.answer.forms.is_empty() => &found.answer.forms,
            _ => &self.forms,
        }
    }

    /// Works out the lines again and shows them from the top.
    fn lay_out(&mut self, cx: &mut Context<Self>) {
        self.lines = lines(
            self.found.as_ref().map(|f| &f.answer),
            self.forms_shown().len(),
            &self.open,
        );
        self.list.reset(self.lines.len());
        cx.notify();
    }

    // ---------------------------------------------------------------- the folder

    fn repos(&self, cx: &App) -> Vec<Repo> {
        let status = self.state.read(cx).status.as_ref();
        let repos = status.into_iter().flat_map(|s| &s.repos);
        repos.filter(|r| r.state != "missing").cloned().collect()
    }

    /// Takes a folder when there is none, or when the one that was chosen is gone.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.repo = self.folder_to_ask(false, cx);
    }

    fn folder_to_ask(&self, opened: bool, cx: &App) -> Option<SharedString> {
        let state = self.state.read(cx);
        // The chosen project, on the pages that are about it.
        let here = match state.place.section.rail() {
            Rail::Projects | Rail::Repository => state.chosen_project(),
            Rail::Dashboard | Rail::Workspaces | Rail::Settings => None,
        };
        let here = here.filter(|_| opened).and_then(|id| state.project(id));
        let active = state.projects_sorted().into_iter().map(|p| p.root.as_str());
        let wanted: Vec<&str> = here
            .map(|p| p.root.as_str())
            .into_iter()
            .chain(self.repo.as_deref())
            .chain(active)
            .collect();
        folder(&self.repos(cx), &wanted)
    }

    fn choose_folder(&mut self, root: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
        if self.repo.as_ref() == Some(&root) {
            return;
        }
        self.repo = Some(root);
        // The same question about the other folder. What was chosen there is not in this one.
        if let Some(question) = self.found.as_ref().map(|f| f.question.clone()) {
            self.ask(question, None, cx);
        }
        cx.notify();
    }

    /// The folder that is asked about, as a menu. It stands beside the tabs.
    pub fn folder_button(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let repos = self.repos(cx);
        let current = self.repo.clone()?;
        let name = repos.iter().find(|r| r.root == current.as_ref())?.name.clone();
        let (view, palette) = (cx.entity(), *p);
        let button = Button::new("ask-folder")
            .icon(icons::folder().size(px(13.)).text_color(p.dim))
            .label(cut(&name, NAME))
            .dropdown_caret(true)
            .ghost()
            // The text of the tabs beside it, and the least height for a click.
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip(format!("The folder that is asked about: {}", style::tilde(&current)))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                repos.iter().fold(menu.scrollable(true).max_h(px(320.)), |menu, repo| {
                    let (view, root) = (view.clone(), SharedString::from(repo.root.clone()));
                    let mut lines = vec![SharedString::from(style::tilde(&repo.root))];
                    if let Some(word) = not_ready(repo) {
                        lines.push(word.into());
                    }
                    menu.item(
                        parts::menu_item(repo.name.clone(), &lines, &palette)
                            .checked(current == root)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.choose_folder(root.clone(), window, cx));
                            }),
                    )
                })
            });
        Some(
            h_flex()
                .flex_none()
                .gap(theme::SM)
                .children(self.asking.is_some().then(|| busy_dots("ask-busy", p)))
                .child(button)
                .into_any_element(),
        )
    }

    // ---------------------------------------------------------------- asking

    fn load_forms(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        let call = self.state.read(cx).call(cx, |c| c.get::<Forms>(ask::FORMS));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let answer = call.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match answer {
                    Ok(answer) => {
                        this.trouble = None;
                        this.forms = answer.forms;
                    }
                    Err(error) => this.trouble = Some(trouble(&error)),
                }
                this.lay_out(cx);
            })
            .ok();
        }));
    }

    fn ask(&mut self, question: String, target: Option<String>, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        self.selected = None;
        let body = ask::body(&repo, &question, target.as_deref());
        let call = self.state.read(cx).call(cx, move |c| c.post::<Answer>(ask::ASK, &body));
        // A new question ends the wait for the one before.
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = call.await;
            this.update(cx, |this, cx| {
                this.asking = None;
                this.open.clear();
                this.selected = None;
                match answer {
                    Ok(answer) => {
                        this.trouble = None;
                        this.found = Some(Found { repo, question, answer });
                    }
                    Err(error) => this.trouble = Some(trouble(&error)),
                }
                this.lay_out(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// After a failure: the question again, or the forms when there was none.
    fn again(&mut self, cx: &mut Context<Self>) {
        let question = self.input.read(cx).value().trim().to_string();
        if question.is_empty() {
            self.load_forms(cx);
        } else {
            self.ask(question, None, cx);
        }
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Form(ix) => {
                let Some(form) = self.forms_shown().get(ix).cloned() else {
                    return;
                };
                let name = stand_ins(&form).into_iter().next();
                self.put(&form, name.clone(), window, cx);
                self.selected = None;
                // A form without a name is a whole question.
                if name.is_none() {
                    self.ask(form, None, cx);
                }
                cx.notify();
            }
            Choice::Candidate(ix) => {
                let Some(found) = &self.found else { return };
                let Some(chosen) = found.answer.candidates.get(ix) else {
                    return;
                };
                let (question, target) = meant(&found.answer, &found.question, chosen);
                self.put(&question, None, window, cx);
                self.ask(question, target, cx);
            }
            Choice::Row(group, row) => {
                let Some(found) = &self.found else { return };
                if has_steps(&found.answer, group, row) {
                    self.toggle(group, row, cx);
                } else {
                    let path = found.answer.groups[group].rows[row].path.clone();
                    self.reveal(&path, cx);
                }
            }
        }
    }

    /// Puts a question into the field, with `name` marked so that typing replaces it.
    fn put(&self, question: &str, name: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let end = question.len();
        self.input.update(cx, |input, cx| {
            input.set_value(question.to_string(), window, cx);
            input.focus(window, cx);
            input.set_selected_range(name.unwrap_or(end..end), cx);
        });
    }

    fn toggle(&mut self, group: usize, row: usize, cx: &mut Context<Self>) {
        let Some(found) = &self.found else { return };
        let steps = found.answer.groups[group].rows[row].chain.len();
        let Some(at) = self.lines.iter().position(|l| *l == Line::Row(group, row)) else {
            return;
        };
        let after = at + 1..at + 1;
        if self.open.remove(&(group, row)) {
            self.lines.drain(at + 1..at + 1 + steps);
            self.list.splice(at + 1..at + 1 + steps, 0);
        } else {
            self.open.insert((group, row));
            self.lines
                .splice(after.clone(), (0..steps).map(|step| Line::Step(group, row, step)));
            self.list.splice(after, steps);
        }
        self.list.remeasure_items(at..at + 1);
        cx.notify();
    }

    /// Shows a file of the answer's folder in the Finder.
    fn reveal(&self, path: &str, cx: &mut Context<Self>) {
        let Some(found) = self.found.as_ref().filter(|_| !path.is_empty()) else {
            return;
        };
        widgets::reveal(&self.state, &found.repo, path, cx);
    }

    // ---------------------------------------------------------------- drawing

    fn line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let Some(line) = self.lines.get(ix).copied() else {
            return div().into_any_element();
        };
        let found = self.found.as_ref().map(|f| &f.answer);
        let drawn = match (line, found) {
            (Line::Intro, _) => intro(&p),
            (Line::Heading(text), _) => heading(text, &p),
            (Line::Forms(pair), _) => self.forms_line(pair, &p, cx),
            (_, None) => div().into_any_element(),
            (Line::Answer, Some(a)) => headline(&a.understood, &a.headline, &p, cx),
            (Line::Reason, Some(a)) => self.reason(a, &p, cx),
            (Line::Group(group), Some(a)) => group_line(a, group, &p),
            (Line::Row(group, row), Some(a)) => self.row(a, (group, row), &p, cx),
            (Line::Step(group, row, step), Some(a)) => self.chain_step(a, (group, row, step), &p, cx),
            (Line::More(group), Some(a)) => quiet(more(a.groups[group].more), &p),
            (Line::Candidate(ix), Some(a)) => self.candidate(a, ix, &p, cx),
            (Line::Note(ix), Some(a)) => note(&a.notes[ix], &p, cx),
            (Line::Source, Some(a)) => quiet(source(a), &p),
        };
        let last = ix + 1 == self.lines.len();
        div()
            .w_full()
            .px(theme::SM)
            .when(last, |s| s.pb(theme::SM))
            .child(drawn)
            .into_any_element()
    }

    /// A line that can be chosen, by a click or with the arrow keys.
    fn chosen(
        &self,
        id: SharedString,
        choice: Choice,
        acts: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (selected, hover) = (self.selected == Some(choice), p.list_hover);
        h_flex()
            .id(id)
            .w_full()
            .min_w_0()
            .min_h(px(ROW))
            .px(theme::MD)
            .gap(theme::MD)
            .rounded(theme::RADIUS_ROW)
            .text_size(theme::CAPTION)
            .text_color(p.ink)
            .when(selected, |s| s.bg(p.list_active))
            .when(!selected && acts, |s| s.hover(move |s| s.bg(hover)))
            .when(acts, |s| {
                s.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(choice, window, cx)))
            })
    }

    fn forms_line(&self, pair: usize, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let cell = |this: &Self, ix: usize, cx: &mut Context<Self>| {
            let Some(form) = this.forms_shown().get(ix) else {
                return div().flex_1().into_any_element();
            };
            let mut pieces = Vec::new();
            let mut from = 0;
            for name in stand_ins(form) {
                pieces.push((form[from..name.start].to_string(), false));
                pieces.push((form[name.clone()].to_string(), true));
                from = name.end;
            }
            pieces.push((form[from..].to_string(), false));
            this.chosen(format!("ask-form-{ix}").into(), Choice::Form(ix), true, p, cx)
                .flex_1()
                .child(div().min_w_0().truncate().child(rich_text(&pieces, p.ink, cx)))
                .into_any_element()
        };
        h_flex()
            .w_full()
            .gap(theme::XS)
            .child(cell(self, pair * 2, cx))
            .child(cell(self, pair * 2 + 1, cx))
            .into_any_element()
    }

    fn reason(&self, answer: &Answer, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let act = match answer.why.as_deref() {
            Some("indexing" | "busy") => Some(
                Button::new("ask-again")
                    .label("Ask again")
                    .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
            ),
            Some(_) => Some(
                Button::new("ask-folders")
                    .label("Open Folders")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenFolders))),
            ),
            None => None,
        };
        v_flex()
            .items_start()
            .gap(theme::MD)
            .child(headline("", &answer.reason, p, cx))
            .children(act.map(|b| {
                div()
                    .px(theme::MD)
                    .child(b.small().rounded(theme::RADIUS_BUTTON).into_any_element())
            }))
            .into_any_element()
    }

    /// `file:line` at the end of a line; a click shows the file.
    fn place(
        &self,
        id: SharedString,
        (path, line): (&str, i64),
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if path.is_empty() {
            return None;
        }
        let place = place(path, line);
        let (ink, path) = (p.ink, path.to_string());
        Some(
            h_flex()
                .flex_1()
                .min_w(relative(0.3))
                .justify_end()
                .child(
                    div()
                        .id(id)
                        .min_w_0()
                        .truncate()
                        // The end of a path says the most.
                        .text_ellipsis_start()
                        .text_right()
                        .font_family(theme::mono(cx))
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(ink))
                        .child(place.clone())
                        .tooltip(wide_tip(format!("Show in Finder: {place}")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.reveal(&path, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    fn row(&self, answer: &Answer, (group, ix): (usize, usize), p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = &answer.groups[group].rows[ix];
        let steps = has_steps(answer, group, ix);
        let acts = steps || !row.path.is_empty();
        // A file is its own place.
        let own_place = row.text == row.path;
        let place = if own_place && row.line <= 1 {
            None
        } else {
            self.place(format!("ask-place-{group}-{ix}").into(), (&row.path, row.line), p, cx)
        };
        let open = self.open.contains(&(group, ix));
        let (words, why) = step_text(&row.text);
        self.chosen(
            format!("ask-row-{group}-{ix}").into(),
            Choice::Row(group, ix),
            acts,
            p,
            cx,
        )
        .child(text(format!("ask-text-{group}-{ix}"), words.to_string()))
        .children(why.map(|why| word(format!("ask-word-{group}-{ix}"), Certainty::Maybe, why, p)))
        .children(place)
        .child(div().flex_none().size(px(12.)).children(steps.then(|| {
            icons::dense_kit(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(12.))
            .text_color(p.dim)
        })))
        .into_any_element()
    }

    /// One step of the way to a row. Only a step that is not certain says so.
    fn chain_step(
        &self,
        answer: &Answer,
        (group, row, ix): (usize, usize, usize),
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = &answer.groups[group].rows[row].chain[ix];
        let id = format!("{group}-{row}-{ix}");
        let sure = Certainty::parse(&step.certainty);
        let why = Guess::parse(&step.guess);
        let place = self.place(format!("ask-step-place-{id}").into(), (&step.path, step.line), p, cx);
        div()
            .pl(theme::MD)
            .child(
                h_flex()
                    .min_h(px(ROW - 4.))
                    .pl(theme::MD)
                    .pr(theme::XXL + theme::MD)
                    .gap(theme::MD)
                    .border_l_1()
                    .border_color(p.hairline)
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(text(format!("ask-step-{id}"), format!("{}. {}", ix + 1, step.text)))
                    .children((sure != Certainty::Certain).then(|| word(format!("ask-step-word-{id}"), sure, why, p)))
                    .children(place),
            )
            .into_any_element()
    }

    fn candidate(&self, answer: &Answer, ix: usize, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let candidate = &answer.candidates[ix];
        let place = self.place(
            format!("ask-candidate-place-{ix}").into(),
            (&candidate.path, candidate.line),
            p,
            cx,
        );
        self.chosen(format!("ask-candidate-{ix}").into(), Choice::Candidate(ix), true, p, cx)
            .child(text(format!("ask-candidate-text-{ix}"), short_name(candidate)))
            .child(div().flex_none().text_color(p.dim).child(candidate.kind.clone()))
            .children(place)
            .into_any_element()
    }

    /// Instead of an answer or the forms: why there are none.
    fn instead(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, title, text, button) = match &self.trouble {
            Some(Trouble::Older) => (icons::download(), "Argus needs an update", OLDER_ENGINE.into(), None),
            Some(Trouble::Failed(why)) => (
                icons::alert(),
                "There is no answer",
                why.clone(),
                Some(
                    Button::new("ask-retry")
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                ),
            ),
            None if self.state.read(cx).status.is_some() && self.repos(cx).is_empty() => (
                icons::folder(),
                "No folder has been read yet",
                "Add a folder, and Argus reads its code. Then you can ask about it.".into(),
                Some(
                    Button::new("ask-add-folder")
                        .label("Open Folders")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenFolders))),
                ),
            ),
            None => return None,
        };
        let button = button.map(|b| b.small().rounded(theme::RADIUS_BUTTON).into_any_element());
        Some(
            h_flex()
                .size_full()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(360.))
                        .child(parts::placeholder(icon, title, text, button, p)),
                )
                .into_any_element(),
        )
    }
}

impl Render for AskView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if let Some(instead) = self.instead(&p, cx) {
            return instead;
        }
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix: usize, _, cx| this.line(ix, cx)),
        )
        .size_full();
        div()
            .id("ask")
            .relative()
            .size_full()
            .child(rows)
            .vertical_scrollbar(&self.list)
            .into_any_element()
    }
}

// ------------------------------------------------------------------------------------------
// Lines without an action of their own
// ------------------------------------------------------------------------------------------

fn intro(p: &Palette) -> AnyElement {
    v_flex()
        .px(theme::MD)
        .pb(theme::SM)
        .gap(theme::XS)
        .child(div().text_size(theme::BODY).text_color(p.ink).child("What you can ask"))
        .child(div().text_size(theme::CAPTION).text_color(p.dim).child(
            "Choose a question and put your own name in. The answer comes from the code graph, not from a model.",
        ))
        .into_any_element()
}

fn heading(text: &'static str, p: &Palette) -> AnyElement {
    div()
        .px(theme::MD)
        .pt(theme::MD)
        .pb(theme::XS)
        .text_size(theme::CAPTION)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.ink)
        .child(text)
        .into_any_element()
}

/// The answer in a sentence, under the question as it was read.
fn headline(understood: &str, text: &str, p: &Palette, cx: &App) -> AnyElement {
    v_flex()
        .w_full()
        .px(theme::MD)
        .pb(theme::XS)
        .gap(theme::XS)
        .when(!understood.is_empty(), |s| {
            s.child(
                div()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(understood.replace('`', "")),
            )
        })
        .child(
            div()
                .text_size(theme::BODY)
                .line_height(relative(1.5))
                .text_color(p.ink)
                .child(rich_text(&segments(text), p.ink, cx)),
        )
        .into_any_element()
}

/// A group: what its rows are, how many, and how sure they are.
fn group_line(answer: &Answer, ix: usize, p: &Palette) -> AnyElement {
    let group = &answer.groups[ix];
    let sure = Certainty::parse(&group.certainty);
    let (title, why) = title(&group.title, sure);
    h_flex()
        .w_full()
        .px(theme::MD)
        .pt(theme::LG)
        .pb(theme::XS)
        .gap(theme::SM)
        .text_size(theme::CAPTION)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title.to_string()),
        )
        .child(
            div()
                .flex_none()
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(widgets::n(group.rows.len() as i64 + group.more)),
        )
        .child(parts::spacer())
        .child(word(format!("ask-group-{ix}"), sure, why, p))
        .into_any_element()
}

/// How sure something is, in a word; the tooltip says what the word means, and of a guess
/// what it rests on.
fn word(id: String, sure: Certainty, why: Guess, p: &Palette) -> AnyElement {
    let (word, meaning) = match sure {
        Certainty::Certain => ("Certain", "Every link was read from the source."),
        Certainty::Maybe => ("Maybe", why.meaning()),
        Certainty::Unknown => (
            "Unknown",
            "The code names something here, but what it leads to is not known.",
        ),
    };
    div()
        .id(SharedString::from(id))
        .flex_none()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(word)
        .tooltip(wide_tip(meaning))
        .into_any_element()
}

/// The text of a row: one line, all of it in the tooltip.
fn text(id: String, text: String) -> AnyElement {
    let text = SharedString::from(text);
    div()
        .id(SharedString::from(id))
        .min_w_0()
        .truncate()
        .child(text.clone())
        .tooltip(wide_tip(text))
        .into_any_element()
}

/// A line that is only for reference.
fn quiet(text: String, p: &Palette) -> AnyElement {
    div()
        .px(theme::MD)
        .py(theme::XS)
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .font_features(theme::tabular())
        .child(text)
        .into_any_element()
}

fn note(text: &str, p: &Palette, cx: &App) -> AnyElement {
    div()
        .px(theme::MD)
        .pt(theme::SM)
        .text_size(theme::LABEL)
        .line_height(relative(1.5))
        .text_color(p.dim)
        .child(rich_text(&segments(text), p.dim, cx))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Without a window
// ------------------------------------------------------------------------------------------

/// The lines of an answer, or of the forms when there is none.
fn lines(answer: Option<&Answer>, forms: usize, open: &HashSet<(usize, usize)>) -> Vec<Line> {
    let forms = || (0..forms.div_ceil(2)).map(Line::Forms);
    let Some(answer) = answer else {
        return std::iter::once(Line::Intro).chain(forms()).collect();
    };
    let candidates = (0..answer.candidates.len()).map(Line::Candidate);
    if !answer.answered {
        let mut out = vec![Line::Reason];
        if !answer.candidates.is_empty() {
            out.push(Line::Heading("Did you mean"));
            out.extend(candidates);
        } else if answer.why.is_none() {
            // The question is at fault, not the graph.
            out.push(Line::Heading("Questions you can ask"));
            out.extend(forms());
        }
        return out;
    }
    let mut out = vec![Line::Answer];
    if answer.asks_which() {
        out.extend(candidates);
        out.extend(notes(answer));
        return out;
    }
    for (g, group) in answer.groups.iter().enumerate() {
        out.push(Line::Group(g));
        for (r, row) in group.rows.iter().enumerate() {
            out.push(Line::Row(g, r));
            if open.contains(&(g, r)) {
                out.extend((0..row.chain.len()).map(|s| Line::Step(g, r, s)));
            }
        }
        if group.more > 0 {
            out.push(Line::More(g));
        }
    }
    if !answer.candidates.is_empty() {
        out.push(Line::Heading("The name also stands for"));
        out.extend(candidates);
    }
    out.extend(notes(answer));
    out.push(Line::Source);
    out
}

/// The notes, without those for a program that calls the API.
fn notes(answer: &Answer) -> impl Iterator<Item = Line> {
    let notes = answer.notes.iter().enumerate();
    notes
        .filter(|(_, note)| !note.contains("as the target"))
        .map(|(ix, _)| Line::Note(ix))
}

/// What can be chosen, in the order of the arrow keys: the forms go down one column, then the other.
fn choices(lines: &[Line], forms: usize) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    let mut right = Vec::new();
    for line in lines {
        match *line {
            Line::Row(group, row) => out.push(Choice::Row(group, row)),
            Line::Candidate(ix) => out.push(Choice::Candidate(ix)),
            Line::Forms(pair) => {
                out.push(Choice::Form(pair * 2));
                right.extend((pair * 2 + 1 < forms).then_some(Choice::Form(pair * 2 + 1)));
            }
            _ => {}
        }
    }
    out.extend(right);
    out
}

/// Whether a row opens to the steps that lead to it. One step is the row itself, and the rows of a
/// way already are its steps.
fn has_steps(answer: &Answer, group: usize, row: usize) -> bool {
    let row = answer.groups.get(group).and_then(|g| g.rows.get(row));
    row.is_some_and(|r| r.chain.len() > 1) && !answer.is_way()
}

/// The folder that is asked about: the first one that is wanted and known, else the first that is
/// ready.
fn folder(repos: &[Repo], wanted: &[&str]) -> Option<SharedString> {
    let known = wanted.iter().find_map(|root| repos.iter().find(|r| r.root == *root));
    known
        .or_else(|| repos.iter().find(|r| r.state == "ready"))
        .or_else(|| repos.first())
        .map(|r| r.root.clone().into())
}

/// A word on a folder that cannot be asked about right now.
fn not_ready(repo: &Repo) -> Option<&'static str> {
    match repo.state.as_str() {
        "indexing" => Some("Being read"),
        "failed" => Some("Could not be read"),
        _ => None,
    }
}

fn trouble(error: &ApiError) -> Trouble {
    if error.is_missing_endpoint() {
        Trouble::Older
    } else {
        Trouble::Failed(error.to_string().into())
    }
}

/// `text` in pieces, with whether a piece is a name: those stand in back-ticks, which are dropped.
fn segments(text: &str) -> Vec<(String, bool)> {
    let pieces = text.split('`').enumerate().map(|(ix, piece)| (piece, ix % 2 == 1));
    pieces
        .filter(|(piece, _)| !piece.is_empty())
        .map(|(piece, name)| (piece.to_string(), name))
        .collect()
}

/// What a guess rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guess {
    Name,
    Base,
    Path,
    Route,
    Other,
}

impl Guess {
    /// Each with the words that the engine writes behind a step or a title.
    const WORDS: [(Self, &str); 5] = [
        (Self::Name, "matched by name only"),
        (Self::Base, "through a base type"),
        (Self::Path, "matched by path only"),
        (Self::Route, "route not certain"),
        (Self::Other, "not certain"),
    ];

    /// The word of a step; an unknown one reads as `Other`.
    fn parse(word: &str) -> Self {
        match word {
            "name" => Self::Name,
            "base" => Self::Base,
            "path" => Self::Path,
            "route" => Self::Route,
            _ => Self::Other,
        }
    }

    fn meaning(self) -> &'static str {
        match self {
            Self::Name => "At least one link was matched by its name only.",
            Self::Base => {
                "At least one call names the method of a base type, and another type may be the one that runs."
            }
            Self::Path => "At least one request was matched to an endpoint by its path only.",
            Self::Route => "Where this route is served was not all read from the source.",
            Self::Other => "At least one link is not certain.",
        }
    }
}

/// `text` without the words for a guess behind it, which stand between `open` and `close`.
fn without_words<'t>(text: &'t str, open: &str, close: &str) -> (&'t str, Option<Guess>) {
    let of = |(guess, words): &(Guess, &str)| {
        let text = text.strip_suffix(close)?.strip_suffix(words)?.strip_suffix(open)?;
        Some((text, Some(*guess)))
    };
    Guess::WORDS.iter().find_map(of).unwrap_or((text, None))
}

/// A step of a way, and what it rests on when it is a guess: that is said with the word for it.
fn step_text(text: &str) -> (&str, Option<Guess>) {
    without_words(text, " (", ")")
}

/// The title of a group without what its word already says, and what its guesses rest on.
fn title(title: &str, sure: Certainty) -> (&str, Guess) {
    match sure {
        Certainty::Maybe => {
            let (title, why) = without_words(title, ", ", "");
            (title, why.unwrap_or(Guess::Other))
        }
        _ => (title, Guess::Other),
    }
}

fn place(path: &str, line: i64) -> String {
    match line {
        0 => path.to_string(),
        line => format!("{path}:{line}"),
    }
}

/// A candidate as it is written in the code: its name and what it belongs to. The place says the rest.
fn short_name(candidate: &Candidate) -> String {
    let name = candidate.name.as_str();
    if candidate.kind == "file" && !candidate.path.is_empty() {
        return style::base_name(&candidate.path).to_string();
    }
    // A name with a space or a slash is an endpoint, and its dots are its own.
    if name.contains([' ', '/']) {
        return name.to_string();
    }
    let mut dots = name.rmatch_indices('.').map(|(at, _)| at);
    match dots.nth(1) {
        Some(at) => name[at + 1..].to_string(),
        None => name.to_string(),
    }
}

/// How many rows of a group are left out.
fn more(n: i64) -> String {
    match n {
        1 => "1 more is not listed".into(),
        n => format!("{} more are not listed", widgets::n(n)),
    }
}

/// What was read for the answer.
fn source(answer: &Answer) -> String {
    let index = &answer.index;
    let mut out = format!("Read from {}", widgets::counted(index.files, "file"));
    if let Some(commit) = index.commit.get(..7) {
        out.push_str(&format!(" at commit {commit}"));
    }
    out.push_str(if index.fresh {
        "."
    } else {
        ". Files have changed since then."
    });
    out
}

/// `text` with at most `most` characters, the last one a "…" when it was cut.
pub fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    let start: String = text.chars().take(most - 1).collect();
    format!("{}…", start.trim_end())
}

/// Where a form has names that stand for the user's own. The daemon's forms all use the names of one
/// example.
fn stand_ins(form: &str) -> Vec<Range<usize>> {
    const NAMES: [&str; 6] = [
        "orders_api/routes.py",
        "POST /orders",
        "create_order",
        "send_email",
        "orders_api",
        "table orders",
    ];
    let mut out: Vec<Range<usize>> = Vec::new();
    for name in NAMES {
        let Some(start) = form.find(name) else { continue };
        // "table" stays: it says what the name is.
        let skip = if name.starts_with("table") { "table ".len() } else { 0 };
        if !out.iter().any(|known| known.contains(&start)) {
            out.push(start + skip..start + name.len());
        }
    }
    out.sort_by_key(|name| name.start);
    out
}

/// The question, and the id that goes with it, after one of the `candidates` was chosen.
///
/// The id alone is enough for a question with one name. With two names the daemon would take it for
/// both when the other one has several meanings too, so there the whole name of the chosen thing is
/// put into the question instead. It is put there after a misspelling as well.
fn meant(answer: &Answer, question: &str, chosen: &Candidate) -> (String, Option<String>) {
    let same = || (question.to_string(), Some(chosen.id.clone()));
    if answer.answered && !answer.is_way() {
        return same();
    }
    let said = if answer.answered {
        &answer.understood
    } else {
        &answer.reason
    };
    let last = chosen.name.rsplit('.').next().unwrap_or_default();
    let named = said.split('`').nth(1).unwrap_or_default();
    let found = [last, named]
        .into_iter()
        .filter(|name| !name.is_empty() && *name != chosen.name)
        .find_map(|name| name_in(question, name));
    match found {
        Some(at) => {
            let question = format!("{}`{}`{}", &question[..at.start], chosen.name, &question[at.end..]);
            (question, (!answer.is_way()).then(|| chosen.id.clone()))
        }
        None => same(),
    }
}

/// Where `name` stands as a whole name in the question, with the back-ticks around it.
fn name_in(question: &str, name: &str) -> Option<Range<usize>> {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | ':');
    question.match_indices(name).find_map(|(start, _)| {
        let end = start + name.len();
        let (before, after) = (&question[..start], &question[end..]);
        if before.ends_with(part) || after.starts_with(|c| part(c) && !matches!(c, '.' | ':')) {
            return None;
        }
        let quoted = before.ends_with('`') && after.starts_with('`');
        Some(if quoted { start - 1..end + 1 } else { start..end })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ask::{Group, Index, Row, Step};

    /// What `GET ask/forms` answers.
    const FORMS: [&str; 16] = [
        "where is create_order defined",
        "who calls create_order",
        "what does create_order call",
        "what breaks if create_order changes",
        "which tests cover create_order",
        "which endpoints use table orders",
        "which tables does POST /orders use",
        "what depends on service orders_api",
        "what does service orders_api depend on",
        "how does create_order reach send_email",
        "who reads table orders",
        "who writes table orders",
        "how many endpoints are there",
        "list services",
        "orders_api/routes.py",
        "create_order",
    ];

    fn row(text: &str, steps: usize) -> Row {
        Row {
            text: text.into(),
            path: "a.py".into(),
            line: 3,
            chain: vec![Step::default(); steps],
            ..Default::default()
        }
    }

    fn candidate(name: &str, kind: &str) -> Candidate {
        Candidate {
            id: "id1".into(),
            name: name.into(),
            kind: kind.into(),
            path: "shop/cart.py".into(),
            line: 4,
        }
    }

    fn answer() -> Answer {
        Answer {
            answered: true,
            form: "impact".into(),
            groups: vec![
                Group {
                    title: "Depends on it".into(),
                    certainty: "certain".into(),
                    rows: vec![row("a calls b", 0), row("c is affected", 2)],
                    more: 7,
                },
                Group {
                    title: "Tests".into(),
                    certainty: "maybe".into(),
                    rows: vec![row("t calls b", 1)],
                    more: 0,
                },
            ],
            notes: vec!["One.".into()],
            ..Default::default()
        }
    }

    #[test]
    fn an_answer_is_laid_out_from_the_headline_to_its_source() {
        let mut answer = answer();
        let closed = [
            Line::Answer,
            Line::Group(0),
            Line::Row(0, 0),
            Line::Row(0, 1),
            Line::More(0),
            Line::Group(1),
            Line::Row(1, 0),
            Line::Note(0),
            Line::Source,
        ];
        assert_eq!(lines(Some(&answer), 16, &HashSet::new()), closed);
        let open = lines(Some(&answer), 16, &HashSet::from([(0, 1)]));
        assert_eq!(open[3..6], [Line::Row(0, 1), Line::Step(0, 1, 0), Line::Step(0, 1, 1)]);
        answer.candidates = vec![candidate("x", "table")];
        let with_others = lines(Some(&answer), 16, &HashSet::new());
        assert_eq!(with_others[7], Line::Heading("The name also stands for"));
        assert_eq!(with_others[8], Line::Candidate(0));
    }

    #[test]
    fn a_row_opens_only_to_more_than_one_step() {
        let mut answer = answer();
        assert!(!has_steps(&answer, 0, 0), "it has none");
        assert!(has_steps(&answer, 0, 1));
        assert!(!has_steps(&answer, 1, 0), "the one step is the row");
        assert!(!has_steps(&answer, 9, 9));
        answer.form = "path".into();
        assert!(!has_steps(&answer, 0, 1), "the rows are the steps");
    }

    #[test]
    fn a_name_with_several_meanings_shows_only_the_choice() {
        let which = Answer {
            answered: true,
            form: "path".into(),
            candidates: vec![candidate("a.run", "function"), candidate("b.run", "function")],
            notes: vec![
                "13 more things have this name.".into(),
                "When both names fit several things, send both ids as the target, with a comma between them.".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            lines(Some(&which), 16, &HashSet::new()),
            [Line::Answer, Line::Candidate(0), Line::Candidate(1), Line::Note(0)],
            "a note for programs is left out"
        );
    }

    #[test]
    fn without_an_answer_the_forms_are_shown() {
        let none = HashSet::new();
        assert_eq!(lines(None, 3, &none), [Line::Intro, Line::Forms(0), Line::Forms(1)]);
        let mut no = Answer {
            reason: "This fits no form.".into(),
            ..Default::default()
        };
        assert_eq!(lines(Some(&no), 2, &none)[2], Line::Forms(0));
        no.candidates = vec![candidate("create_order", "function")];
        assert_eq!(
            lines(Some(&no), 2, &none),
            [Line::Reason, Line::Heading("Did you mean"), Line::Candidate(0)]
        );
        no.candidates.clear();
        no.why = Some("indexing".into());
        assert_eq!(
            lines(Some(&no), 2, &none),
            [Line::Reason],
            "the question is not at fault"
        );
    }

    #[test]
    fn the_arrow_keys_go_down_one_column_of_the_forms_and_then_the_other() {
        let all = choices(&lines(None, 5, &HashSet::new()), 5);
        let order: Vec<usize> = all
            .iter()
            .map(|c| match c {
                Choice::Form(ix) => *ix,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(order, [0, 2, 4, 1, 3]);
        let rows = choices(&lines(Some(&answer()), 5, &HashSet::from([(0, 1)])), 5);
        assert_eq!(rows, [Choice::Row(0, 0), Choice::Row(0, 1), Choice::Row(1, 0)]);
    }

    #[test]
    fn every_form_marks_the_names_to_replace() {
        let named = FORMS.map(|form| {
            let names: Vec<&str> = stand_ins(form).into_iter().map(|at| &form[at]).collect();
            names.join(" + ")
        });
        let expected = [
            "create_order",
            "create_order",
            "create_order",
            "create_order",
            "create_order",
            "orders",
            "POST /orders",
            "orders_api",
            "orders_api",
            "create_order + send_email",
            "orders",
            "orders",
            "",
            "",
            "orders_api/routes.py",
            "create_order",
        ];
        assert_eq!(named, expected);
    }

    #[test]
    fn the_folder_of_the_page_comes_first_and_a_ready_one_last() {
        let repo = |root: &str, state: &str| Repo {
            root: root.into(),
            state: state.into(),
            ..Default::default()
        };
        let repos = [repo("/a", "indexing"), repo("/b", "ready"), repo("/c", "ready")];
        assert_eq!(folder(&repos, &["/x", "/c", "/a"]).as_deref(), Some("/c"));
        assert_eq!(folder(&repos, &[]).as_deref(), Some("/b"));
        assert_eq!(folder(&repos[..1], &["/x"]).as_deref(), Some("/a"));
        assert_eq!(folder(&[], &["/a"]), None);
    }

    #[test]
    fn names_stand_in_back_ticks() {
        let of = |text: &str| {
            segments(text)
                .into_iter()
                .map(|(t, name)| if name { t.to_uppercase() } else { t })
        };
        let joined: Vec<String> = of("`a` has 1 caller: `b`.").collect();
        assert_eq!(joined, ["A", " has 1 caller: ", "B", "."]);
        assert_eq!(segments("plain"), [("plain".to_string(), false)]);
        assert!(segments("").is_empty());
    }

    #[test]
    fn a_title_does_not_repeat_its_word() {
        let long = "Endpoints, matched by name only";
        assert_eq!(title(long, Certainty::Maybe), ("Endpoints", Guess::Name));
        assert_eq!(title(long, Certainty::Certain).0, long);
        assert_eq!(title("Handled by, route not certain", Certainty::Maybe).0, "Handled by");
        assert_eq!(title("Direct, not certain", Certainty::Maybe), ("Direct", Guess::Other));
        assert_eq!(
            title("Uses its model", Certainty::Maybe),
            ("Uses its model", Guess::Other)
        );
        assert_eq!(
            step_text("1. a calls b (matched by name only)"),
            ("1. a calls b", Some(Guess::Name))
        );
        assert_eq!(
            step_text("2. a requests GET /b (matched by path only)"),
            ("2. a requests GET /b", Some(Guess::Path))
        );
        assert_eq!(
            step_text("3. b calls Card.refund (through a base type)"),
            ("3. b calls Card.refund", Some(Guess::Base))
        );
        assert_eq!(step_text("4. b calls c"), ("4. b calls c", None));
    }

    #[test]
    fn every_reason_is_known_by_its_word_and_by_its_words() {
        for (guess, words) in Guess::WORDS {
            assert_eq!(step_text(&format!("a calls b ({words})")).1, Some(guess));
        }
        let known = ["name", "base", "path", "route", "other"].map(Guess::parse);
        assert_eq!(known, Guess::WORDS.map(|(guess, _)| guess));
        assert_eq!(Guess::parse(""), Guess::Other);
    }

    #[test]
    fn a_candidate_is_named_as_in_the_code() {
        let short = |name: &str, kind: &str| short_name(&candidate(name, kind));
        assert_eq!(short("api.engine.Cart.create_order", "method"), "Cart.create_order");
        assert_eq!(short("run", "function"), "run");
        assert_eq!(short("GET /v1.0/a.b.c", "endpoint"), "GET /v1.0/a.b.c");
        assert_eq!(short("shop.cart", "file"), "cart.py");
    }

    #[test]
    fn the_source_says_when_files_have_changed() {
        let mut answer = Answer {
            index: Index {
                commit: "b1d396a88dff".into(),
                files: 1_234,
                at: 1,
                fresh: true,
            },
            ..Default::default()
        };
        assert_eq!(source(&answer), "Read from 1,234 files at commit b1d396a.");
        answer.index.fresh = false;
        answer.index.commit.clear();
        assert_eq!(source(&answer), "Read from 1,234 files. Files have changed since then.");
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(cut("shop", 24), "shop");
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(
            (more(1), more(1_376)),
            ("1 more is not listed".into(), "1,376 more are not listed".into())
        );
    }

    #[test]
    fn an_older_daemon_is_told_from_one_that_fails() {
        let status = |message: &str| ApiError::Status {
            status: 400,
            message: message.into(),
        };
        assert_eq!(trouble(&status("no such endpoint")), Trouble::Older);
        assert_eq!(
            trouble(&status("the disk is full")),
            Trouble::Failed("the disk is full".into())
        );
    }

    #[test]
    fn a_chosen_thing_goes_with_the_question() {
        let mut which = Answer {
            answered: true,
            form: "callers".into(),
            understood: "What `retain` stands for".into(),
            ..Default::default()
        };
        let chosen = candidate("api.Engine.retain", "method");
        let id = Some("id1".to_string());
        assert_eq!(
            meant(&which, "who calls retain", &chosen),
            ("who calls retain".into(), id.clone())
        );
        // Two names: one id would be taken for both.
        which.form = "path".into();
        let (question, target) = meant(&which, "how does retain reach api.retain?", &chosen);
        assert_eq!(question, "how does `api.Engine.retain` reach api.retain?");
        assert_eq!(target, None);
        let embed = candidate("api.embed.embed", "function");
        which.understood = "What `embed` stands for".into();
        assert_eq!(
            meant(&which, "how does `x.embed.retain` reach embed?", &embed).0,
            "how does `x.embed.retain` reach `api.embed.embed`?"
        );
        // The whole name is there already and still has several meanings.
        assert_eq!(meant(&which, "how does a reach `api.embed.embed`", &embed).1, id);
    }

    #[test]
    fn a_misspelled_name_is_put_right() {
        let no = Answer {
            reason: "Nothing in the graph is called `creat_order`. Names that are close are listed.".into(),
            ..Default::default()
        };
        let (question, target) = meant(
            &no,
            "who calls `creat_order`",
            &candidate("shop.create_order", "function"),
        );
        assert_eq!(question, "who calls `shop.create_order`");
        assert_eq!(target.as_deref(), Some("id1"));
    }
}

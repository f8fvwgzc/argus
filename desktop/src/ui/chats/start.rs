//! Starting a chat: the project or a folder, whether the agent works in it or in a worktree of its own,
//! what it may do, the model, and the first message. Return adds a line, ⌘Return starts.

use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Pixels, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::data::Taken;
use super::draft::Draft;
use super::model::{ModelButtons, Pick};
use super::page::obstacles;
use super::pictures::{self, Pictures};
use super::{ChatData, words};
use crate::api::chat::{ChatStatus, Message, NewChat};
use crate::api::projects::Project;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::column;
use crate::ui::projects::style;
use crate::ui::widgets::Tone;
use crate::ui::{composer, icons, parts, widgets};

/// Where the text of a choice begins, beside its circle. The text is as wide as the row without the circle,
/// so the end of the row leaves the same room.
const ROW_TEXT: Pixels = px(33.);
/// The room under the text of a choice for the button of the branch.
const BRANCH_ROOM: Pixels = px(38.);
/// A window lower than this has the choices closer to each other: in the smallest one
/// ([`theme::WINDOW_MIN`]) the last of them was under the message box.
const LOW: Pixels = px(720.);

/// Where a chat works.
#[derive(Debug, Clone, PartialEq)]
enum Folder {
    Project(SharedString),
    /// A folder that need not belong to a project.
    Other(PathBuf),
}

/// What is chosen for the next chat.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    folder: Option<Folder>,
    /// The project of the list when it was last looked at.
    listed: Option<SharedString>,
    /// The agent gets a worktree of its own.
    worktree: bool,
    /// What the worktree starts from; `None`: the default branch.
    branch: Option<String>,
    /// `None`: what was set before.
    access: Option<&'static str>,
    /// `None`: what is set in Codex.
    model: Option<Pick>,
}

impl Choice {
    /// The list shows this project now. When that is another one than before, the next chat is for
    /// it, whatever was chosen.
    fn list_moved(&mut self, listed: &Option<SharedString>) -> bool {
        let before = std::mem::replace(&mut self.listed, listed.clone());
        listed.is_some() && before != *listed
    }

    /// Another folder: its branches are others.
    fn choose(&mut self, folder: Folder) {
        if self.folder.as_ref() != Some(&folder) {
            (self.worktree, self.branch) = (false, None);
            self.folder = Some(folder);
        }
    }

    /// The model of the next chat: the chosen one. Where Codex cannot be had that is the first one
    /// of this computer.
    fn model(&self, status: &ChatStatus) -> Option<Pick> {
        let first = || {
            let model = status.models.iter().find(|m| m.is_own() && !status.codex.ready)?;
            (!status.codex.error.is_empty()).then(|| Pick {
                model: model.id.clone(),
                effort: model.effort.clone(),
            })
        };
        self.model.clone().or_else(first)
    }

    /// What the agent may do; `set`: as Codex's settings have it, which counts when nothing is chosen.
    fn access(&self, own: bool, set: &str) -> &'static words::Access {
        words::access_of(own, self.access.unwrap_or(set))
    }

    /// Argus's own agent changes files nowhere but in a worktree, so there is no choice.
    fn needs_worktree(&self, own: bool, set: &str) -> bool {
        own && self.access(own, set).id == "work"
    }

    /// The chat works in a new worktree of the project.
    fn is_apart(&self, own: bool, set: &str) -> bool {
        let is_project = matches!(self.folder, Some(Folder::Project(_)));
        is_project && (self.worktree || self.needs_worktree(own, set))
    }

    /// The new chat; `None` while there is no folder. `default_branch` is that of the project, and
    /// `set` the access when nothing is chosen.
    fn chat(
        &self,
        text: String,
        images: Vec<String>,
        status: &ChatStatus,
        set: &str,
        default_branch: &str,
    ) -> Option<NewChat> {
        let (project_id, folder) = match self.folder.as_ref()? {
            Folder::Project(id) => (Some(id.to_string()), None),
            Folder::Other(folder) => (None, Some(folder.to_string_lossy().into_owned())),
        };
        let model = self.model(status);
        let own = is_own(status, model.as_ref());
        let worktree = self.is_apart(own, set);
        let branch = self.branch.as_deref().unwrap_or(default_branch);
        Some(NewChat {
            project_id,
            folder,
            place: if worktree { "new_worktree" } else { "folder" }.into(),
            branch: if worktree { branch.into() } else { String::new() },
            trust: None,
            message: Message {
                text,
                images,
                access: Some(self.access(own, set).id.to_string()),
                model: model.as_ref().map(|pick| pick.model.clone()),
                effort: model.map(|pick| pick.effort).filter(|e| !e.is_empty()),
            },
        })
    }
}

/// The next chat is one with Argus's own agent: its model is of this computer, chosen here or set in
/// Codex.
fn is_own(status: &ChatStatus, model: Option<&Pick>) -> bool {
    status.is_own(model.map_or(&status.defaults.model, |pick| &pick.model))
}

/// The page that starts a chat.
pub struct StartView {
    state: Entity<AppState>,
    data: Entity<ChatData>,
    choice: Choice,
    input: Entity<TextareaState>,
    pictures: Entity<Pictures>,
    /// The page was shown when the state was last looked at.
    shown: bool,
    /// The window is low ([`LOW`]): the choices stand closer, so that the last of them is not
    /// under the message box.
    low: bool,
    _subscriptions: Vec<Subscription>,
}

impl StartView {
    pub fn new(state: Entity<AppState>, data: Entity<ChatData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = composer::input("What should be done?", window, cx);
        input.update(cx, |input, cx| input.set_submit_on_enter(false, cx));
        let pictures = cx.new(|_| Pictures::new(state.clone()));
        let draft = data.read(cx).drafts.new.clone();
        let choice = draft.show(&input, &pictures, window, cx);
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.observe(&pictures, |_, _, cx| cx.notify()),
            // A letter that is still being composed is no change, but it is in the box.
            cx.observe(&input, |_, _, cx| cx.notify()),
            cx.observe_self(Self::keep),
            cx.subscribe_in(&data, window, |this, _, taken: &Taken, window, cx| {
                if let Taken::Message { to: None, .. } = taken {
                    // What was written since may have gone along into the chat.
                    let draft = this.data.read(cx).drafts.new.clone();
                    this.choice = draft.show(&this.input, &this.pictures, window, cx);
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { secondary: true, .. } = event {
                    this.start(cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            data,
            choice,
            input,
            pictures,
            shown: false,
            low: false,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    /// Takes the project of the list, and at first the one that was open last.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let shown = state.place.is_chats() && state.place.chat.is_none();
        let comes = comes(&mut self.shown, shown);
        if !shown {
            return;
        }
        let there = |p: &&Project| !p.missing;
        let listed = state.scoped_project().map(|p| SharedString::from(p.id.clone()));
        let project = if self.choice.list_moved(&listed) {
            listed.as_ref().and_then(|id| state.project(id)).filter(there)
        } else if self.choice.folder.is_none() {
            let last = state.current_project().filter(there);
            last.or_else(|| state.projects_sorted().into_iter().find(there))
        } else {
            None
        };
        let project = project.map(|p| SharedString::from(p.id.clone()));
        if let Some(id) = project {
            self.choose(Folder::Project(id), cx);
        }
        if comes {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// What stands in the box, and what is chosen.
    fn draft(&self, cx: &App) -> Draft<Choice> {
        Draft::of(&self.input, &self.pictures, self.choice.clone(), cx)
    }

    /// Leaves it with the chats, at every change: the window can close any time.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        self.data.update(cx, |data, _| data.drafts.new = draft);
    }

    fn choose(&mut self, folder: Folder, cx: &mut Context<Self>) {
        if let Folder::Project(id) = &folder {
            self.data.update(cx, |data, cx| data.load_project(id, cx));
        }
        self.choice.choose(folder);
        cx.notify();
    }

    fn project<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Project> {
        match &self.choice.folder {
            Some(Folder::Project(id)) => self.state.read(cx).project(id),
            _ => None,
        }
    }

    /// Asks for a folder.
    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            this.update(cx, |this, cx| match answer {
                Ok(Ok(Some(folders))) => {
                    if let Some(folder) = folders.into_iter().next() {
                        this.choose(this.known(folder, cx), cx);
                    }
                }
                Ok(Err(error)) => this.state.update(cx, |s, cx| s.say(error.to_string(), Tone::Bad, cx)),
                // Cancelled, or the dialog is gone without an answer.
                Ok(Ok(None)) | Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// A folder as the project it is, if it is one.
    fn known(&self, folder: PathBuf, cx: &Context<Self>) -> Folder {
        let state = self.state.read(cx);
        let project = state
            .projects_sorted()
            .into_iter()
            .find(|p| !p.missing && folder == Path::new(&p.root));
        match project {
            Some(project) => Folder::Project(project.id.clone().into()),
            None => Folder::Other(folder),
        }
    }

    /// What is known of both agents, and whether the next chat is one with Argus's own.
    fn status(&self, cx: &Context<Self>) -> (std::sync::Arc<ChatStatus>, bool) {
        let status = self.data.read(cx).status.clone().unwrap_or_default();
        let own = is_own(&status, self.choice.model(&status).as_ref());
        (status, own)
    }

    fn is_ready(&self, cx: &Context<Self>) -> bool {
        let (data, (_, own)) = (self.data.read(cx), self.status(cx));
        let (has_words, has_pictures) = (
            !composer::text(&self.input, cx).is_empty(),
            !self.pictures.read(cx).is_empty(),
        );
        let can = match own {
            true => has_words && !has_pictures,
            false => data.is_ready() && (has_words || has_pictures),
        };
        can && !data.starting && self.choice.folder.is_some()
    }

    /// The chat as it is chosen and written now.
    fn chat(&self, cx: &Context<Self>) -> Option<NewChat> {
        let branch = self
            .project(cx)
            .and_then(|p| p.default_branch.clone())
            .unwrap_or_default();
        let (text, images) = (composer::text(&self.input, cx), self.pictures.read(cx).paths());
        let (status, _) = self.status(cx);
        let set = &status.defaults.access;
        self.choice.chat(text, images, &status, set, &branch)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.begin(None, cx);
    }

    /// `trust`: what the user says to the folder's own settings for Codex.
    fn begin(&mut self, trust: Option<bool>, cx: &mut Context<Self>) {
        if !self.is_ready(cx) {
            return;
        }
        if let Some(chat) = self.chat(cx) {
            self.data
                .update(cx, |data, cx| data.start(NewChat { trust, ..chat }, cx));
        }
    }

    // ---------------------------------------------------------------- parts

    /// What the folder's own settings for Codex would do, and a button for each answer. No key
    /// gives one.
    fn untrusted(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let why = self.data.read(cx).untrusted(&self.chat(cx)?)?;
        let ready = self.is_ready(cx);
        let answer = |id: &'static str, label: &'static str, trust: bool| {
            Button::new(id)
                .label(label)
                .small()
                .flex_none()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(!ready)
                .on_click(cx.listener(move |this, _, _, cx| this.begin(Some(trust), cx)))
        };
        let answers = h_flex()
            .gap(theme::SM)
            .child(answer("chat-trust-no", "Start without them", false))
            .child(answer("chat-trust", "Trust this folder and start", true));
        let banner = widgets::banner(Tone::Warn, p)
            .flex_col()
            .items_start()
            .gap(theme::SM)
            .text_size(theme::CAPTION)
            .child(div().w_full().child(why))
            .child(answers);
        Some(column(div().pb(theme::SM).child(banner)).into_any_element())
    }

    fn folder_button(&self, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let name = match &self.choice.folder {
            Some(Folder::Project(id)) => state.project(id).map(|p| p.name.clone()),
            Some(Folder::Other(folder)) => Some(style::base_name(&folder.to_string_lossy()).to_string()),
            None => None,
        };
        let projects = state.projects_sorted().into_iter().filter(|p| !p.missing);
        let projects: Vec<(SharedString, String)> = projects
            .map(|p| (p.id.clone().into(), state.known().full_name(p)))
            .collect();
        let (view, current) = (cx.entity(), self.choice.folder.clone());
        parts::head_button("chat-folder")
            .label(name.unwrap_or_else(|| "Choose a folder".into()))
            .dropdown_caret(true)
            .min_w_0()
            .dropdown_menu(move |menu, _, _| {
                let other = view.clone();
                let menu = projects
                    .iter()
                    .fold(menu.scrollable(true).max_h(px(420.)), |menu, (id, name)| {
                        let (view, folder) = (view.clone(), Folder::Project(id.clone()));
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(current.as_ref() == Some(&folder))
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.choose(folder.clone(), cx));
                                }),
                        )
                    });
                menu.separator().item(
                    PopupMenuItem::new("Another folder…")
                        .on_click(move |_, _, cx| other.update(cx, |this, cx| this.choose_folder(cx))),
                )
            })
            .into_any_element()
    }

    /// Whether it works in the folder or in a worktree of its own.
    fn places(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (status, own) = self.status(cx);
        let set = &status.defaults.access;
        let (apart, no_choice) = (self.choice.is_apart(own, set), self.choice.needs_worktree(own, set));
        let project = self.project(cx);
        let folder = match &self.choice.folder {
            Some(Folder::Other(folder)) => style::tilde(&folder.to_string_lossy()),
            _ => project.map(|p| style::tilde(&p.root)).unwrap_or_default(),
        };
        let here = match project.and_then(|p| p.current_branch.clone()).filter(|b| !b.is_empty()) {
            Some(branch) => format!("{folder}, on {branch}"),
            None => folder,
        };
        // Only a repository can have worktrees.
        let repository = project.filter(|p| p.key_kind == "git");
        let in_worktree = repository.filter(|_| apart);
        let worktree = (no_choice || repository.is_some()).then(|| {
            let text = "Beside the project's folder: other work in it goes on undisturbed.";
            let is_chosen = apart || no_choice;
            let row = row(
                "chat-place-worktree",
                is_chosen,
                ("In a new worktree", text),
                self.low,
                p,
            );
            row.when(in_worktree.is_some(), |s| s.pb(BRANCH_ROOM))
        });
        let in_folder = (!no_choice).then(|| row("chat-place-folder", !apart, ("In the folder", here), self.low, p));
        let places = choices("chat-places", Some(usize::from(apart && !no_choice)))
            .children(in_folder)
            .children(worktree)
            .on_click(cx.listener(move |this, ix: &usize, _, cx| {
                // A choice from before counts again when there is one.
                if !no_choice {
                    this.choice.worktree = *ix == 1;
                }
                cx.notify();
            }));
        // It stands in the last row and is no part of it: a control in another one is lost to the keyboard.
        let branch = in_worktree.map(|project| {
            let button = self.branch_button(project, cx);
            div().absolute().left(ROW_TEXT).bottom(theme::SM).child(button)
        });
        div().relative().child(places).children(branch).into_any_element()
    }

    /// The branch a new worktree starts from.
    fn branch_button(&self, project: &Project, cx: &Context<Self>) -> AnyElement {
        let detail = self.data.read(cx).project.value.clone();
        let branches = detail
            .iter()
            .filter(|d| d.project.id == project.id)
            .flat_map(|d| &d.branches);
        let mut names: Vec<String> = branches.map(|b| b.name.clone()).collect();
        let chosen = self.choice.branch.clone().or(project.default_branch.clone());
        if let Some(chosen) = chosen.clone().filter(|c| !names.contains(c)) {
            names.insert(0, chosen);
        }
        let view = cx.entity();
        Button::new("chat-branch")
            .label(match &chosen {
                Some(branch) => format!("from {branch}"),
                None => "Choose a branch".into(),
            })
            .dropdown_caret(true)
            .small()
            .flex_none()
            .max_w(px(220.))
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                names
                    .iter()
                    .fold(menu.scrollable(true).max_h(px(420.)), |menu, branch| {
                        let (view, branch) = (view.clone(), branch.clone());
                        menu.item(
                            PopupMenuItem::new(branch.clone())
                                .checked(chosen.as_ref() == Some(&branch))
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.choice.branch = Some(branch.clone());
                                        cx.notify();
                                    });
                                }),
                        )
                    })
            })
            .into_any_element()
    }

    fn accesses(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (status, own) = self.status(cx);
        let full = status.defaults.full_access;
        let accesses = words::accesses(own);
        let chosen = self.choice.access(own, &status.defaults.access).id;
        choices("chat-accesses", accesses.iter().position(|access| access.id == chosen))
            .children(accesses.iter().map(|access| {
                let id = format!("chat-access-{}", access.id);
                row(
                    id,
                    access.id == chosen,
                    (access.name, words::access_text(access, full)),
                    self.low,
                    p,
                )
            }))
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.choice.access = accesses.get(*ix).map(|access| access.id);
                cx.notify();
            }))
            .into_any_element()
    }

    fn message_box(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let (status, own) = self.status(cx);
        let model = self.choice.model(&status);
        let set = Pick::as_set(&status.models, &status.defaults);
        let name = words::as_set(&status.models, &set);
        let not_listed = words::not_listed(&status, &set).filter(|_| model.is_none());
        let no_codex = Some(status.codex.error.replace('`', "")).filter(|why| !why.is_empty());
        let view = cx.entity();
        let left = ModelButtons {
            id: "chat-start-model",
            models: &status.models,
            chosen: model.as_ref(),
            as_set: no_codex.is_none().then_some((set, name)),
            disabled: false,
            no_codex,
        }
        .build(p, move |pick, cx| {
            view.update(cx, |this, cx| {
                this.choice.model = pick;
                cx.notify();
            })
        });
        let label = match data.is_ready() {
            _ if data.starting => "Starting…",
            false if !own => "Codex is starting…",
            _ => "Start",
        };
        let start = Button::new("chat-start")
            .label(label)
            .primary()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(!self.is_ready(cx))
            .on_click(cx.listener(|this, _, _, cx| this.start(cx)));
        let access = self.choice.access(own, &status.defaults.access);
        let has_pictures = !self.pictures.read(cx).is_empty();
        let hint = match status.codex.note.as_str() {
            _ if own && has_pictures => pictures::NOT_OWN.to_string(),
            note if !own && !data.is_ready() && !note.is_empty() => note.to_string(),
            _ => {
                let hint = words::start_hint(access, status.defaults.full_access);
                match not_listed {
                    Some(more) => format!("{hint} {more}"),
                    None => hint,
                }
            }
        };
        composer::composer_with(
            &self.input,
            pictures::extras(&self.pictures, &self.input, p, cx),
            Some(hint.into()),
            left,
            (!own)
                .then(|| pictures::button("chat-start-pictures", &self.pictures))
                .into_iter()
                .chain([start.into_any_element()])
                .collect(),
            p,
        )
    }
}

/// The choices of a group, below each other.
fn choices(id: &'static str, chosen: Option<usize>) -> RadioGroup {
    RadioGroup::vertical(id).flex_none().gap(px(2.)).selected_index(chosen)
}

/// One of them: its name, and a sentence that says what it means. `low`: in a low window, with
/// less room around it.
fn row(
    id: impl Into<SharedString>,
    chosen: bool,
    (name, text): (&'static str, impl Into<SharedString>),
    low: bool,
    p: &Palette,
) -> Radio {
    let (hover, text) = (p.hover, text.into());
    Radio::new(id.into())
        .accessibility_label(name)
        .aria_description(text.clone())
        .w_full()
        .min_h(px(if low { 28. } else { 36. }))
        .pl(theme::MD)
        .pr(ROW_TEXT)
        .py(if low { theme::XS } else { theme::SM })
        .rounded(theme::RADIUS_ROW)
        .cursor_pointer()
        .when(chosen, |s| s.bg(p.list_active))
        .when(!chosen, |s| s.hover(move |s| s.bg(hover)))
        .child(div().text_size(theme::MESSAGE).child(name))
        .when(!text.is_empty(), |s| {
            s.child(div().text_size(theme::LABEL).text_color(p.dim).child(text))
        })
}

/// The name of a group of lines.
fn group(name: &'static str, rows: AnyElement, p: &Palette) -> AnyElement {
    v_flex()
        .id(name)
        .role(Role::Group)
        .aria_label(name)
        .gap(theme::XS)
        .child(
            div()
                .px(theme::MD)
                .text_size(theme::LABEL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.dim)
                .child(name),
        )
        .child(rows)
        .into_any_element()
}

impl Render for StartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        self.low = window.viewport_size().height < LOW;
        let around = if self.low { theme::SM } else { theme::LG };
        let (status, own) = self.status(cx);
        let header = parts::ReaderHeader {
            id: "chat-start-header",
            lead: vec![
                icons::messages().size(px(15.)).flex_none().into_any_element(),
                div().flex_none().child("New chat").into_any_element(),
            ],
            actions: Vec::new(),
            title: h_flex()
                .min_w_0()
                .gap(theme::MD)
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Ask {} in", words::agent(own))),
                )
                .child(self.folder_button(cx))
                .into_any_element(),
            meta: if own { Vec::new() } else { obstacles(&status, &p) },
        }
        .build(&p);
        v_flex()
            .size_full()
            .bg(p.surface)
            .child(header)
            .child(
                div().flex_1().min_h_0().overflow_y_scrollbar().child(column(
                    v_flex()
                        .py(around)
                        .gap(around)
                        .child(group("Where it works", self.places(&p, cx), &p))
                        .child(group("What it may do", self.accesses(&p, cx), &p)),
                )),
            )
            .children(self.untrusted(&p, cx))
            .child(self.message_box(&p, cx))
    }
}

/// True when the page comes into sight again. `was`: it was in sight at the last look.
fn comes(was: &mut bool, shown: bool) -> bool {
    !std::mem::replace(was, shown) && shown
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_page_comes_into_sight_each_time_it_was_left() {
        let mut was = false;
        let looks = [true, true, false, false, true].map(|shown| comes(&mut was, shown));
        assert_eq!(looks, [true, false, false, false, true]);
    }

    #[test]
    fn a_new_chat_names_only_what_was_chosen() {
        let mut choice = Choice::default();
        let status = ChatStatus::default();
        let chat = |choice: &Choice| {
            let chat = choice.chat("Why?".into(), Vec::new(), &status, "work", "main");
            chat.map(|c| json!(c))
        };
        assert_eq!(chat(&choice), None, "there is no folder");
        choice.choose(Folder::Project("p1".into()));
        assert_eq!(
            chat(&choice).unwrap(),
            json!({"project_id": "p1", "place": "folder", "branch": "", "text": "Why?", "images": [], "access": "work"})
        );
        choice.worktree = true;
        assert_eq!(chat(&choice).unwrap()["branch"], "main");
        choice.branch = Some("feat/x".into());
        choice.access = Some("ask");
        choice.model = Some(Pick {
            model: "sol".into(),
            effort: "high".into(),
        });
        assert_eq!(
            chat(&choice).unwrap(),
            json!({"project_id": "p1", "place": "new_worktree", "branch": "feat/x", "text": "Why?", "images": [],
                   "access": "ask", "model": "sol", "effort": "high"})
        );
    }

    #[test]
    fn argus_agent_changes_files_only_in_a_worktree() {
        let mut status: ChatStatus = crate::api::models::from_value(&json!({
            "codex": {"ready": true},
            "models": [{"id": "sol", "default": true},
                       {"id": "local/small", "agent": "argus", "effort": "medium"}]}));
        let mut choice = Choice::default();
        choice.choose(Folder::Project("p1".into()));
        let chat = |choice: &Choice, status: &ChatStatus| {
            let chat = choice.chat("Why?".into(), Vec::new(), status, "ask", "main").unwrap();
            let (message, place) = (chat.message, chat.place);
            (message.model.unwrap_or_default(), message.access.unwrap(), place)
        };
        let said = |model: &str, access: &str, place: &str| (model.to_string(), access.to_string(), place.to_string());
        assert_eq!(chat(&choice, &status), said("", "ask", "folder"), "Codex, as it is set");
        // Without Codex it is the model of this computer. It cannot ask, so it reads.
        status.codex = crate::api::models::from_value(&json!({"error": "Codex is not installed."}));
        assert_eq!(chat(&choice, &status), said("local/small", "read", "folder"));
        choice.access = Some("work");
        assert_eq!(chat(&choice, &status), said("local/small", "work", "new_worktree"));
        // Codex starts: nothing is chosen for the user.
        status.codex = Default::default();
        assert_eq!(chat(&choice, &status), said("", "work", "folder"));
        status.defaults.model = "local/small".into();
        assert_eq!(chat(&choice, &status), said("", "work", "new_worktree"), "set in Codex");
    }

    #[test]
    fn a_page_that_is_made_anew_has_the_folder_that_was_chosen() {
        let mut choice = Choice::default();
        let list = Some(SharedString::from("p1"));
        assert!(choice.list_moved(&list), "at first the project of the list");
        choice.choose(Folder::Project("p1".into()));
        choice.choose(Folder::Other("/notes".into()));
        let mut kept = choice.clone();
        assert!(!kept.list_moved(&list), "the list is where it was");
        assert_eq!(kept, choice);
        assert!(!kept.list_moved(&None), "all chats");
        assert!(kept.list_moved(&list), "the project was opened again");
        assert!(kept.list_moved(&Some("p2".into())));
    }

    #[test]
    fn what_was_chosen_stays_for_the_next_chat() {
        let choice = Choice {
            access: Some("ask"),
            folder: Some(Folder::Other("/notes".into())),
            ..Default::default()
        };
        let mut draft = Draft {
            text: "Why?".into(),
            files: vec!["/a.png".into()],
            picks: choice.clone(),
        };
        draft.sent(&Message {
            text: "Why?".into(),
            images: vec!["/a.png".into()],
            ..Default::default()
        });
        assert_eq!(
            draft,
            Draft {
                picks: choice,
                ..Default::default()
            }
        );
    }

    #[test]
    fn another_folder_has_other_branches() {
        let mut choice = Choice {
            worktree: true,
            branch: Some("feat/x".into()),
            access: Some("ask"),
            folder: Some(Folder::Project("p1".into())),
            ..Default::default()
        };
        let same = choice.clone();
        choice.choose(Folder::Project("p1".into()));
        assert_eq!(choice, same, "the same one changes nothing");
        choice.choose(Folder::Other("/notes".into()));
        assert_eq!(
            (choice.worktree, choice.branch.clone(), choice.access),
            (false, None, Some("ask"))
        );
        // A folder without a project has no worktree of its own.
        choice.worktree = true;
        let chat = choice.chat(String::new(), Vec::new(), &ChatStatus::default(), "work", "main");
        let chat = chat.unwrap();
        assert_eq!(
            (chat.folder.as_deref(), chat.place.as_str()),
            (Some("/notes"), "folder")
        );
    }
}

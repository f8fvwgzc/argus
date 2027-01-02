//! What the user does to a project as a whole, from the sidebar and from its head (DESIGN.md
//! section 4): open a folder as one, give it a name, another folder or services, remove it from
//! Argus. And the page while no project is open ([`first_page`]).
//!
//! ```text
//!  Open a project                     Rename project      Services of shop-mono     Remove … from Argus?
//!  Folder [___________] Choose        Name [______]       apps/api   [api   ] ×     (asks once)
//!  A folder with 2 repositories …     Cancel  Save        apps/web   [web   ] ×
//!  Name   [___________]                                   [folder to add  ] Add
//!  Folders Codex worked in            Change the folder   Find again  Cancel  Save
//!   shop-api   ~/src/shop-api         Folder [___] Choose
//!  Cancel  Open                       Cancel  Change
//! ```
//!
//! Each is a dialog of the main window over the page that is shown. Nothing is checked here that
//! the engine checks: what it refuses is shown in its own words under the field it is about, and
//! the dialog stays open with what was typed. The system's folder dialog opens only on a click
//! on "Choose"; opening the sheet asks the system for nothing. After each change the project
//! list is asked for again ([`AppState::refresh`]). Paths and names are never logged.

use std::path::Path;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::{data, style};
use crate::api::projects::{FolderLook, Project, Service};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::{self, Tone};
use crate::ui::{icons, parts};

/// What the page without a project says about folders.
pub const NEW_NOTE: &str = "A project is a folder. Argus finds the repositories in it.";
/// What the sheet that gives a project another folder says.
pub const MOVE_NOTE: &str = "The name, the issues and the chats stay with the project.";
/// What the question before a removal says.
pub const REMOVE_NOTE: &str = "It only leaves the list in Argus. The folder, your chats in Codex and the issues stay. \
                               Open the folder again, and they are back.";
/// How many folders are offered: the ones that were worked in last.
const OFFERED: usize = 12;
/// A typed folder is looked at when the typing has stopped for this long.
const LOOK_AFTER: Duration = Duration::from_millis(300);

// ------------------------------------------------------------------------------------------
// What is sent and what is said
// ------------------------------------------------------------------------------------------

/// A typed folder as it is sent: no space around it, `~` as the home folder, no `/` at its end.
/// Anything else is left as it was typed: the engine says what is wrong with it.
pub fn folder_of(typed: &str, home: Option<&Path>) -> String {
    let typed = typed.trim();
    let home = home.and_then(Path::to_str).map(|home| home.trim_end_matches('/'));
    let folder = match (typed.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => typed.to_string(),
    };
    match folder.trim_end_matches('/') {
        "" if folder.starts_with('/') => "/".to_string(),
        cut => cut.to_string(),
    }
}

/// A typed folder of a service as it is sent: relative to the project's root, with no `./` before
/// it and no `/` after it. One that was typed (or pasted) with the root before it loses the root.
pub fn service_path(typed: &str, root: &str) -> String {
    let typed = typed.trim();
    let root = root.trim_end_matches('/');
    let inside = typed
        .strip_prefix(root)
        .filter(|rest| !root.is_empty() && rest.starts_with('/'));
    let mut path = inside.unwrap_or(typed).trim_matches('/');
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches('/');
    }
    path.to_string()
}

/// Why a folder is not sent at all, in the words of the sheet: the engine takes a full path only.
fn folder_refusal(folder: &str) -> Option<&'static str> {
    (!folder.starts_with('/')).then_some("Give the whole path of the folder: it starts with / or ~.")
}

/// A refusal of the engine in the words of the sheet: its names of the fields become those of
/// the sheet, and its code marks go.
fn plain_refusal(refusal: &str) -> String {
    let words = match refusal {
        r if r.starts_with("`root` ") => r.replacen("`root`", "The folder", 1),
        r if r.starts_with("`name` ") => r.replacen("`name`", "The name", 1),
        r => r.to_string(),
    };
    words.replace('`', "")
}

/// The field the engine's words are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Folder,
    Name,
}

/// Where a refusal of `POST projects` is shown: what names `name` under the name, all else (the
/// folder, an older engine, an engine that does not answer) under the folder.
fn field_of(refusal: &str) -> Field {
    if refusal.starts_with("`name`") {
        Field::Name
    } else {
        Field::Folder
    }
}

/// What is said after a project was made, when it is not the folder that was typed: a folder
/// inside a repository gives the project of that repository.
fn made_words(typed: &str, project: &Project) -> Option<String> {
    (project.key_kind == "git" && project.root.trim_end_matches('/') != typed).then(|| {
        format!(
            "This folder is part of the repository {}. Its project is shown.",
            project.name
        )
    })
}

/// What a folder would be as a project, in one sentence under the field.
fn look_words(look: &FolderLook, open: Option<&str>) -> String {
    if let Some(name) = open {
        return format!("This folder is open already: {name}.");
    }
    let names = |names: Vec<&str>| match names.len() {
        0..=4 => names.join(", "),
        n => format!("{} and {} more", names[..3].join(", "), n - 3),
    };
    let services = || names(look.services.iter().map(|service| service.name.as_str()).collect());
    let inside = || names(look.inside.iter().map(|one| one.name.as_str()).collect());
    if look.around {
        let name = &look.name;
        return format!("A folder in the git repository {name}. The whole repository becomes the project.");
    }
    match (look.git, look.inside.len(), look.services.len()) {
        (true, _, 0) => "A git repository.".into(),
        (true, _, 1) => format!("A git repository with 1 service: {}.", services()),
        (true, _, n) => format!("A git repository with {n} services: {}.", services()),
        (false, 0, _) if look.wide => {
            "This folder holds more than one project. Choose the folder of the project in it.".into()
        }
        (false, 0, _) => "A plain folder without a git repository: issues and chats work, branches do not.".into(),
        (false, 1, _) => format!("A folder with 1 repository: {}.", inside()),
        (false, n, _) => format!("A folder with {n} repositories: {}.", inside()),
    }
}

/// What is said after a removal. `listed`: the project is still in the list.
fn removed_words(name: &str, listed: bool) -> String {
    if listed {
        format!("{name} stays listed: Codex worked in its folder, or Argus has a graph of it.")
    } else {
        format!("{name} was removed from Argus. Its folder was not touched.")
    }
}

/// What is said after the services were found again.
fn found_words(services: usize) -> String {
    match services {
        0 => "No services found: this is a plain project.".into(),
        1 => "Found 1 service.".into(),
        n => format!("Found {n} services."),
    }
}

/// The paths of a services sheet with `typed` added: unchanged when nothing was typed or the
/// folder is listed already.
fn with_added(mut paths: Vec<String>, typed: &str, root: &str) -> Vec<String> {
    let path = service_path(typed, root);
    if !path.is_empty() && !paths.contains(&path) {
        paths.push(path);
    }
    paths
}

/// The service the place is narrowed to is not among `services` any more.
fn lost(chosen: Option<&str>, services: &[Service]) -> bool {
    chosen.is_some_and(|path| !services.iter().any(|s| s.path == path))
}

// ------------------------------------------------------------------------------------------
// Parts of a sheet
// ------------------------------------------------------------------------------------------

/// A field under its name, with what the engine refused under it.
fn field(name: &'static str, control: impl IntoElement, refusal: Option<SharedString>, p: &Palette) -> AnyElement {
    v_flex()
        .gap(theme::XS)
        .child(
            div()
                .text_size(theme::CAPTION)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.dim)
                .child(name),
        )
        .child(control)
        .children(refusal.map(|why| refused(why, p)))
        .into_any_element()
}

fn refused(why: SharedString, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .text_color(p.bad)
        .child(why)
        .into_any_element()
}

fn quiet(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(text.into())
        .into_any_element()
}

fn button(id: &'static str, label: &'static str) -> Button {
    overlay::button(id, label)
}

/// The project a sheet is opened for, if it is still listed.
fn listed(state: &Entity<AppState>, id: &str, cx: &App) -> Option<Project> {
    state.read(cx).project(id).cloned()
}

// ------------------------------------------------------------------------------------------
// Open a project, and another folder for one
// ------------------------------------------------------------------------------------------

/// The sheet that opens a folder as a project, or gives a project another folder.
struct NewForm {
    state: Entity<AppState>,
    /// The project that gets another folder; `None`: a folder is opened.
    project: Option<String>,
    folder: Entity<InputState>,
    name: Entity<InputState>,
    /// What the folder in the field is, once the engine looked at it.
    look: Option<FolderLook>,
    /// The folder that was looked at last, and the look that is on its way.
    looked: String,
    looking: Option<Task<()>>,
    /// The button was pressed. It stays so while the dialog closes; only a refusal ends it.
    sent: bool,
    /// Why the last try was refused, in the engine's words.
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the sheet that opens a project. The system's folder dialog is not opened by this.
pub fn open_new(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    open_form(state, None, "Open a project".into(), window, cx);
}

/// Opens the sheet that gives the project `id` another folder.
pub fn open_folder(state: &Entity<AppState>, id: &str, window: &mut Window, cx: &mut App) {
    let Some(project) = listed(state, id, cx) else { return };
    let title = format!("Change the folder of {}", project.name);
    open_form(state, Some(project.id), title, window, cx);
}

fn open_form(state: &Entity<AppState>, project: Option<String>, title: String, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    let form = cx.new(|cx| NewForm::new(state, project, window, cx));
    let dialog = overlay::open(title, Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.folder.update(cx, |input, cx| input.focus(window, cx));
    });
}

/// Opens a folder that Argus knows already as a project, with one click.
pub fn open_at(state: &Entity<AppState>, root: String, cx: &mut App) {
    let app = state.clone();
    let task = state
        .read(cx)
        .call(cx, move |client| data::make_project(client, &root, None));
    cx.spawn(async move |cx| {
        let answer = task.await;
        app.update(cx, |s, cx| match answer {
            Ok(project) => {
                s.select_project(project.id, cx);
                s.refresh(cx);
            }
            Err(error) => s.say(error.to_string(), Tone::Bad, cx),
        });
    })
    .detach();
}

/// A folder that can be opened: its name, and where it is.
fn offer(at: usize, project: &Project, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = p.list_hover;
    h_flex()
        .id(("folder-offer", at))
        .w_full()
        .flex_none()
        .h(px(36.))
        .px(theme::SM)
        .gap(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(
            match project.is_repository() {
                true => icons::git_branch(),
                false => icons::folder(),
            }
            .size(theme::LG)
            .flex_none()
            .text_color(p.icon),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(200.))
                .truncate()
                .text_size(theme::MESSAGE)
                .child(project.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(style::tilde(&project.root)),
        )
}

/// The page while no project is open: what one is, the button that opens one, and the folders
/// Codex worked in, each one click away.
pub fn first_page(state: &Entity<AppState>, p: &Palette, cx: &App) -> AnyElement {
    let offers = state.read(cx).known().to_open().into_iter().take(OFFERED);
    let offers: Vec<AnyElement> = offers
        .enumerate()
        .map(|(at, project)| {
            let (app, root) = (state.clone(), project.root.clone());
            offer(at, project, p)
                .on_click(move |_, _, cx| open_at(&app, root.clone(), cx))
                .into_any_element()
        })
        .collect();
    let app = state.clone();
    let list = (!offers.is_empty()).then(|| {
        v_flex()
            .w_full()
            .pt(theme::XXL)
            .gap(theme::XS)
            .child(
                div()
                    .px(theme::SM)
                    .pb(theme::XS)
                    .text_size(theme::CAPTION)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.dim)
                    .child("Folders Codex worked in"),
            )
            .children(offers)
    });
    v_flex()
        .id("first-project")
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .child(
            v_flex()
                .w(px(480.))
                .flex_none()
                .py(px(72.))
                .items_center()
                .gap(theme::SM)
                .child(icons::folder().size(px(32.)).text_color(p.icon))
                .child(
                    div()
                        .pt(theme::SM)
                        .text_size(theme::HEADING)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Open your first project"),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(theme::MESSAGE)
                        .text_color(p.dim)
                        .child(NEW_NOTE),
                )
                .child(
                    div().pt(theme::SM).child(
                        button("first-project-open", "Choose a folder")
                            .primary()
                            .on_click(move |_, window, cx| open_new(&app, window, cx)),
                    ),
                )
                .children(list),
        )
        .into_any_element()
}

/// In place of the issues of a folder that is shown and is none of the user's projects, such as
/// one that a session led to: an empty board would not say why it is empty.
pub fn guest_page(state: &Entity<AppState>, project: &Project, p: &Palette) -> AnyElement {
    let (app, root) = (state.clone(), project.root.clone());
    let open = button("guest-project-open", "Open as a project")
        .primary()
        .on_click(move |_, _, cx| open_at(&app, root.clone(), cx))
        .into_any_element();
    parts::empty_card(
        icons::folder(),
        format!("{} is not in your projects", project.name),
        "Open it as a project to plan work for it. What was noted for it before is there again.",
        Some(open),
        p,
    )
}

impl NewForm {
    fn new(state: Entity<AppState>, project: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder("/Users/you/src/shop"));
        cx.observe(&folder, |this, _, cx| this.look(cx)).detach();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Optional. Without one, the folder's name."));
        for input in [&folder, &name] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.make(window, cx);
                }
            })
            .detach();
        }
        Self {
            state,
            project,
            folder,
            name,
            look: None,
            looked: String::new(),
            looking: None,
            sent: false,
            refusal: None,
            dialog: None,
        }
    }

    /// The folder as it would be sent.
    fn root(&self, cx: &App) -> String {
        folder_of(&self.folder.read(cx).value(), crate::cli::home_dir().as_deref())
    }

    /// Asks the engine what the folder in the field is, once the typing has stopped. What it
    /// refuses it says when the button is pressed: a folder that is half typed is no mistake.
    fn look(&mut self, cx: &mut Context<Self>) {
        let root = self.root(cx);
        if root == self.looked {
            return;
        }
        (self.look, self.looking) = (None, None);
        self.looked = root.clone();
        cx.notify();
        if folder_refusal(&root).is_some() {
            return;
        }
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK_AFTER).await;
            let asked = this.update(cx, |this, cx| {
                this.state.read(cx).call(cx, move |client| data::look_at(client, &root))
            });
            let Ok(asked) = asked else { return };
            let look = asked.await.ok();
            this.update(cx, |this, cx| {
                this.look = look.filter(|look| !look.root.is_empty());
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts a folder into the field.
    fn take(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.refusal = None;
        self.folder.update(cx, |input, cx| input.set_value(folder, window, cx));
        cx.notify();
    }

    /// The system's dialog for a folder; its answer goes into the field.
    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            this.update_in(cx, |this, window, cx| match answer {
                Ok(Ok(Some(folders))) => {
                    if let Some(folder) = folders.into_iter().next() {
                        this.take(folder.to_string_lossy().to_string(), window, cx);
                    }
                }
                Ok(Err(error)) => {
                    this.refusal = Some(error.to_string().into());
                    cx.notify();
                }
                // Cancelled, or the dialog is gone without an answer.
                Ok(Ok(None)) | Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root(cx);
        if root.is_empty() || self.sent {
            return;
        }
        if let Some(why) = folder_refusal(&root) {
            self.refusal = Some(why.into());
            return cx.notify();
        }
        let name = self.name.read(cx).value().trim().to_string();
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let (state, typed, moved) = (self.state.clone(), root.clone(), self.project.clone());
        let task = state.read(cx).call(cx, move |client| match moved {
            Some(id) => data::move_project(client, &id, &root),
            None => data::make_project(client, &root, Some(&name)),
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = task.await.map_err(|error| error.to_string());
            if let Ok(project) = &made {
                // Also when the sheet was closed meanwhile: the project is there.
                let (id, words) = (project.id.clone(), made_words(&typed, project));
                state.update(cx, |s, cx| {
                    s.select_project(id, cx);
                    s.refresh(cx);
                    if let Some(words) = words {
                        s.say(words, Tone::Neutral, cx);
                    }
                });
            }
            let refused = made.err();
            let shown = this.update_in(cx, |this, window, cx| {
                this.answered(refused.clone(), window, cx);
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }

    /// Closes the sheet, or keeps what was typed and shows why it was refused.
    fn answered(&mut self, refused: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match refused {
            None => {
                if let Some(dialog) = self.dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
            }
            Some(why) => (self.sent, self.refusal) = (false, Some(why.into())),
        }
        cx.notify();
    }
}

impl Render for NewForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let empty = self.root(cx).is_empty();
        let at = self.refusal.as_deref().map(field_of);
        let refusal = |field: Field| {
            let shown = self.refusal.as_deref().filter(|_| at == Some(field));
            shown.map(|why| SharedString::from(plain_refusal(why)))
        };
        let folder = h_flex()
            .gap(theme::SM)
            .child(div().flex_1().min_w_0().child(Input::new(&self.folder)))
            .child(
                button("project-choose", "Choose")
                    .disabled(self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
            );
        let moves = self.project.is_some();
        // What the folder is stands right under its field.
        let open = self.look.as_ref().and_then(|look| look.opened.as_deref());
        let open = open
            .filter(|id| self.project.as_deref() != Some(*id))
            .and_then(|id| self.state.read(cx).project(id))
            .map(|project| project.name.clone());
        let note = match &self.look {
            Some(look) => Some(look_words(look, open.as_deref())),
            None => moves.then(|| MOVE_NOTE.into()),
        };
        let under = v_flex()
            .gap(theme::SM)
            .child(field("Folder", folder, refusal(Field::Folder), &p))
            .children(note.map(|note| quiet(note, &p)));
        // The folders Codex worked in, while none is in the field yet.
        let offers: Vec<AnyElement> = match moves || !empty {
            true => Vec::new(),
            false => {
                let known = self.state.read(cx).known();
                let offered: Vec<Project> = known.to_open().into_iter().take(OFFERED).cloned().collect();
                let row = |(at, project): (usize, Project)| {
                    let root = project.root.clone();
                    offer(at, &project, &p)
                        .on_click(cx.listener(move |this, _, window, cx| this.take(root.clone(), window, cx)))
                        .into_any_element()
                };
                offered.into_iter().enumerate().map(row).collect()
            }
        };
        let body = v_flex()
            .gap(theme::LG)
            .child(under)
            .when(!moves, |s| {
                s.child(field("Name", Input::new(&self.name), refusal(Field::Name), &p))
            })
            .when(!offers.is_empty(), |s| {
                let list = v_flex()
                    .id("folder-offers")
                    .w_full()
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .children(offers);
                s.child(field("Folders Codex worked in", list, None, &p))
            });
        let foot = overlay::foot()
            .child(overlay::cancel("project-new-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("project-make", if moves { "Change folder" } else { "Open project" })
                    .primary()
                    .loading(self.sent)
                    .disabled(empty || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

// ------------------------------------------------------------------------------------------
// Rename
// ------------------------------------------------------------------------------------------

/// The sheet that gives a project a name.
struct RenameForm {
    state: Entity<AppState>,
    project: String,
    name: Entity<InputState>,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the sheet that names the project `id`.
pub fn open_rename(state: &Entity<AppState>, id: &str, window: &mut Window, cx: &mut App) {
    let Some(project) = listed(state, id, cx) else { return };
    let state = state.clone();
    let form = cx.new(|cx| RenameForm::new(state, &project, window, cx));
    let dialog = overlay::open("Rename project", Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl RenameForm {
    fn new(state: Entity<AppState>, project: &Project, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The found name")
                .default_value(project.name.clone())
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save(window, cx);
            }
        })
        .detach();
        Self {
            state,
            project: project.id.clone(),
            name,
            sent: false,
            refusal: None,
            dialog: None,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sent {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let (state, id) = (self.state.clone(), self.project.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| data::rename_project(client, &id, &name));
        cx.spawn_in(window, async move |this, cx| {
            let refused = task.await.err().map(|error| error.to_string());
            if refused.is_none() {
                state.update(cx, |s, cx| s.refresh(cx));
            }
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => (this.sent, this.refusal) = (false, Some(why.into())),
                }
                cx.notify();
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }
}

impl Render for RenameForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Name", Input::new(&self.name), self.refusal.clone(), &p))
            .child(quiet("Leave it empty to use the found name again.", &p));
        let foot = overlay::foot()
            .child(
                overlay::cancel("project-rename-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                button("project-rename-save", "Save")
                    .primary()
                    .loading(self.sent)
                    .disabled(self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

// ------------------------------------------------------------------------------------------
// Remove
// ------------------------------------------------------------------------------------------

/// Asks once, then removes the project `id` from Argus. Never its folder.
pub fn ask_remove(state: &Entity<AppState>, id: &str, window: &mut Window, cx: &mut App) {
    let Some(project) = listed(state, id, cx) else { return };
    let (state, id, name) = (state.clone(), project.id.clone(), project.name.clone());
    overlay::Question::new(format!("Remove {name} from Argus?"))
        .text(REMOVE_NOTE)
        .deletes("Remove project")
        .ask(window, cx, move |_, cx| remove(&state, id.clone(), name.clone(), cx));
}

fn remove(state: &Entity<AppState>, id: String, name: String, cx: &mut App) {
    let app = state.clone();
    let asked = id.clone();
    let task = state
        .read(cx)
        .call(cx, move |client| data::remove_project(client, &asked));
    cx.spawn(async move |cx| {
        let answer = task.await;
        app.update(cx, |s, cx| match answer {
            Ok(removed) => {
                if !removed.listed {
                    s.left_project(&id, cx);
                }
                s.refresh(cx);
                s.say(removed_words(&name, removed.listed), Tone::Ok, cx);
            }
            Err(error) => s.say(error.to_string(), Tone::Bad, cx),
        });
    })
    .detach();
}

// ------------------------------------------------------------------------------------------
// Services
// ------------------------------------------------------------------------------------------

/// A service in the sheet: its folder, and the field of its name.
struct ServiceRow {
    path: String,
    name: Entity<InputState>,
}

/// What a services sheet waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    Save,
    Find,
}

/// The sheet that sets the services of a project.
struct ServicesForm {
    state: Entity<AppState>,
    project: String,
    /// The project's folder: a path that is typed with it before loses it.
    root: String,
    rows: Vec<ServiceRow>,
    /// The folder to add.
    add: Entity<InputState>,
    sent: Option<Sent>,
    refusal: Option<SharedString>,
    /// What "Find again" found.
    note: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the sheet with the services of the project `id`.
pub fn open_services(state: &Entity<AppState>, id: &str, window: &mut Window, cx: &mut App) {
    let Some(project) = listed(state, id, cx) else { return };
    let title = format!("Services of {}", project.name);
    let state = state.clone();
    let form = cx.new(|cx| ServicesForm::new(state, &project, window, cx));
    let dialog = overlay::open(title, Width::Large, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.add.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl ServicesForm {
    fn new(state: Entity<AppState>, project: &Project, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let add =
            cx.new(|cx| InputState::new(window, cx).placeholder("A folder inside the project, for example apps/api"));
        cx.observe(&add, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&add, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.add(window, cx);
            }
        })
        .detach();
        let mut form = Self {
            state,
            project: project.id.clone(),
            root: project.root.clone(),
            rows: Vec::new(),
            add,
            sent: None,
            refusal: None,
            note: None,
            dialog: None,
        };
        form.show(&project.services, window, cx);
        form
    }

    /// Shows `services` in place of the rows there are.
    fn show(&mut self, services: &[Service], window: &mut Window, cx: &mut Context<Self>) {
        self.rows = services
            .iter()
            .map(|service| self.row(service.path.clone(), service.name.clone(), window, cx))
            .collect();
    }

    fn row(&self, path: String, name: String, window: &mut Window, cx: &mut Context<Self>) -> ServiceRow {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The folder's name")
                .default_value(name)
        });
        ServiceRow { path, name }
    }

    /// Adds the folder that was typed, unless it is listed already.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.add.read(cx).value().to_string();
        let paths = self.rows.iter().map(|row| row.path.clone()).collect();
        let added = with_added(paths, &typed, &self.root);
        if let Some(path) = added.get(self.rows.len()).cloned() {
            let row = self.row(path, String::new(), window, cx);
            self.rows.push(row);
        }
        (self.refusal, self.note) = (None, None);
        self.add.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn services(&self, cx: &App) -> Vec<Service> {
        let service = |row: &ServiceRow| Service {
            name: row.name.read(cx).value().trim().to_string(),
            path: row.path.clone(),
        };
        self.rows.iter().map(service).collect()
    }

    /// Saves the list, or has the engine find the services again.
    fn send(&mut self, what: Sent, window: &mut Window, cx: &mut Context<Self>) {
        if self.sent.is_some() {
            return;
        }
        let services = (what == Sent::Save).then(|| self.services(cx));
        (self.sent, self.refusal, self.note) = (Some(what), None, None);
        cx.notify();
        let (state, id) = (self.state.clone(), self.project.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| data::set_services(client, &id, services.as_deref()));
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            if let Ok(project) = &answer {
                let services = project.services.clone();
                state.update(cx, |s, cx| {
                    // The board is not left narrowed to a service that is gone.
                    if lost(s.place.service.as_deref(), &services) {
                        s.set_service(None, cx);
                    }
                    s.refresh(cx);
                });
            }
            let refused = answer.as_ref().err().cloned();
            let shown = this.update_in(cx, |this, window, cx| {
                this.answered(what, answer, window, cx);
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }

    /// After a save the sheet closes; after "Find again" it shows what was found; a refusal
    /// leaves everything as it was typed.
    fn answered(&mut self, what: Sent, answer: Result<Project, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.sent = None;
        match (answer, what) {
            (Ok(_), Sent::Save) => {
                // It stays "sent" while it closes.
                self.sent = Some(Sent::Save);
                if let Some(dialog) = self.dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
            }
            (Ok(project), Sent::Find) => {
                self.show(&project.services, window, cx);
                self.note = Some(found_words(project.services.len()).into());
            }
            (Err(why), _) => self.refusal = Some(why.into()),
        }
        cx.notify();
    }

    fn rows(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            return quiet("No services: this is a plain project.", p);
        }
        let rows = self.rows.iter().enumerate().map(|(at, row)| {
            let path: SharedString = row.path.clone().into();
            h_flex()
                .w_full()
                .gap(theme::SM)
                .child(
                    div()
                        .id(SharedString::from(format!("service-path-{at}")))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(widgets::wide_tip(path.clone()))
                        .child(widgets::mono(path, cx).truncate()),
                )
                .child(div().flex_none().w(px(200.)).child(Input::new(&row.name)))
                .child(
                    parts::row_button(
                        SharedString::from(format!("service-remove-{at}")),
                        icons::close(),
                        "Remove from the list",
                    )
                    .disabled(self.sent.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if at < this.rows.len() {
                            this.rows.remove(at);
                            (this.refusal, this.note) = (None, None);
                            cx.notify();
                        }
                    })),
                )
        });
        v_flex()
            .id("services-rows")
            .w_full()
            .max_h(px(280.))
            .overflow_y_scroll()
            .gap(theme::XS)
            .children(rows)
            .into_any_element()
    }
}

impl Render for ServicesForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let busy = self.sent.is_some();
        let nothing = self.add.read(cx).value().trim().is_empty();
        let said = match (&self.refusal, &self.note) {
            (Some(why), _) => Some(refused(why.clone(), &p)),
            (None, Some(note)) => Some(quiet(note.clone(), &p)),
            (None, None) => None,
        };
        let body = v_flex()
            .gap(theme::MD)
            .child(self.rows(&p, cx))
            .child(
                h_flex()
                    .gap(theme::SM)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.add)))
                    .child(
                        button("service-add", "Add")
                            .disabled(nothing || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .children(said);
        let foot = overlay::foot()
            .child(
                button("services-find", "Find again")
                    .ghost()
                    .tooltip("Look through the folder for its services, and forget this list")
                    .loading(self.sent == Some(Sent::Find))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.send(Sent::Find, window, cx))),
            )
            .child(overlay::gap())
            .child(overlay::cancel("services-cancel", busy).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("services-save", "Save")
                    .primary()
                    .loading(self.sent == Some(Sent::Save))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.send(Sent::Save, window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_folder_is_sent_without_what_is_around_it() {
        let home = Path::new("/Users/dev");
        let of = |typed: &str| folder_of(typed, Some(home));
        assert_eq!(of("  /Users/dev/src/shop/ "), "/Users/dev/src/shop");
        assert_eq!(of("~/src/shop"), "/Users/dev/src/shop");
        assert_eq!(of("~"), "/Users/dev");
        assert_eq!(of("/"), "/");
        assert_eq!(of("   "), "");
        // Not the home folder: left as typed, and the engine says what is wrong with it.
        assert_eq!(of("~other/src"), "~other/src");
        assert_eq!(of("src/shop"), "src/shop");
        assert_eq!(folder_of("~/src", None), "~/src", "nobody knows the home folder");
        assert_eq!(folder_of("~/src", Some(Path::new("/Users/dev/"))), "/Users/dev/src");
    }

    #[test]
    fn a_folder_is_described_before_it_is_opened() {
        let service = |name: &str| Service {
            name: name.into(),
            path: format!("apps/{name}"),
        };
        let inside = |name: &str| crate::api::projects::RepositoryInside {
            name: name.into(),
            on: "main".into(),
        };
        let folder = FolderLook::default();
        let git = FolderLook {
            git: true,
            ..Default::default()
        };
        assert_eq!(look_words(&git, None), "A git repository.");
        let many = FolderLook {
            services: ["api", "web", "worker", "docs", "admin"].map(service).into(),
            ..git.clone()
        };
        assert_eq!(
            look_words(&many, None),
            "A git repository with 5 services: api, web, worker and 2 more."
        );
        let holds = |names: &[&str]| FolderLook {
            inside: names.iter().map(|name| inside(name)).collect(),
            ..folder.clone()
        };
        assert_eq!(look_words(&holds(&["api"]), None), "A folder with 1 repository: api.");
        assert_eq!(
            look_words(&holds(&["api", "web"]), None),
            "A folder with 2 repositories: api, web."
        );
        assert!(look_words(&folder, None).starts_with("A plain folder without a git repository"));
        let wide = FolderLook {
            wide: true,
            ..folder.clone()
        };
        assert!(look_words(&wide, None).starts_with("This folder holds more than one project."));
        let part = FolderLook {
            around: true,
            name: "shop".into(),
            ..many.clone()
        };
        assert_eq!(
            look_words(&part, None),
            "A folder in the git repository shop. The whole repository becomes the project."
        );
        assert_eq!(
            look_words(&holds(&["api"]), Some("Work")),
            "This folder is open already: Work."
        );
    }

    #[test]
    fn a_folder_of_a_service_is_sent_from_the_root_of_the_project() {
        let of = |typed: &str| service_path(typed, "/Users/dev/src/shop");
        assert_eq!(of("apps/api"), "apps/api");
        assert_eq!(of(" ./apps/api/ "), "apps/api");
        assert_eq!(of("/Users/dev/src/shop/apps/api"), "apps/api");
        assert_eq!(
            of("/Users/dev/src/shop"),
            "Users/dev/src/shop",
            "the root itself is no service"
        );
        // Another folder that only begins like the root is not inside it.
        assert_eq!(of("/Users/dev/src/shop-two/api"), "Users/dev/src/shop-two/api");
        assert_eq!(of(""), "");
        assert_eq!(service_path("apps/api", ""), "apps/api");
    }

    #[test]
    fn a_folder_is_added_to_the_services_once() {
        let root = "/work/shop";
        let paths = vec!["apps/api".to_string()];
        assert_eq!(with_added(paths.clone(), "apps/web/", root), ["apps/api", "apps/web"]);
        assert_eq!(with_added(paths.clone(), "/work/shop/apps/api", root), ["apps/api"]);
        assert_eq!(with_added(paths.clone(), "  ", root), ["apps/api"]);
        assert_eq!(with_added(Vec::new(), "worker", root), ["worker"]);
    }

    #[test]
    fn a_refusal_is_said_in_the_words_of_the_sheet() {
        // A folder that is no full path is not sent: the engine would name its own field.
        assert!(folder_refusal("notes").is_some_and(|why| !why.contains('`') && !why.contains("root")));
        assert!(folder_refusal("./notes").is_some());
        assert_eq!(folder_refusal("/Users/me/notes"), None);
        assert_eq!(
            folder_refusal(&folder_of("~/notes", Some(Path::new("/Users/me")))),
            None
        );
        // What the engine refuses: no code marks, and the names the sheet has.
        assert_eq!(
            plain_refusal("`root` must be an absolute path, got notes"),
            "The folder must be an absolute path, got notes"
        );
        assert_eq!(
            plain_refusal("`name` is too long: at most 80 characters"),
            "The name is too long: at most 80 characters"
        );
        assert_eq!(plain_refusal("/tmp/x does not exist"), "/tmp/x does not exist");
        // Where it stands is read from the engine's own words, as before.
        assert_eq!(field_of("`name` is too long"), Field::Name);
    }

    #[test]
    fn a_refusal_stands_under_the_field_it_is_about() {
        assert_eq!(
            field_of("`name` has 81 characters, at most 80 are allowed"),
            Field::Name
        );
        assert_eq!(field_of("`name` must be a text"), Field::Name);
        assert_eq!(field_of("`root` must be an absolute path, got notes"), Field::Folder);
        assert_eq!(field_of("/Users/dev/none does not exist"), Field::Folder);
        // An older engine, or one that does not run: under the first field.
        assert_eq!(field_of(crate::api::OLDER_ENGINE), Field::Folder);
        assert_eq!(field_of(""), Field::Folder);
    }

    #[test]
    fn the_user_is_told_when_the_project_is_another_one_than_the_folder() {
        let project = |kind: &str, root: &str| Project {
            name: "shop-mono".into(),
            root: root.into(),
            key_kind: kind.into(),
            ..Default::default()
        };
        assert_eq!(made_words("/work/shop", &project("git", "/work/shop")), None);
        assert_eq!(made_words("/work/shop", &project("git", "/work/shop/")), None);
        assert_eq!(
            made_words("/work/shop/apps/api", &project("git", "/work/shop")).as_deref(),
            Some("This folder is part of the repository shop-mono. Its project is shown.")
        );
        // A plain folder whose path the system spells in another way is still that folder.
        assert_eq!(made_words("/tmp/notes", &project("folder", "/private/tmp/notes")), None);
    }

    #[test]
    fn what_is_said_after_a_removal_and_after_a_search() {
        assert_eq!(
            removed_words("Field notes", false),
            "Field notes was removed from Argus. Its folder was not touched."
        );
        assert_eq!(
            removed_words("shop-mono", true),
            "shop-mono stays listed: Codex worked in its folder, or Argus has a graph of it."
        );
        assert_eq!(found_words(0), "No services found: this is a plain project.");
        assert_eq!(found_words(1), "Found 1 service.");
        assert_eq!(found_words(4), "Found 4 services.");
    }

    #[test]
    fn a_service_that_is_gone_no_longer_narrows_the_project() {
        let services = [Service {
            name: "api".into(),
            path: "apps/api".into(),
        }];
        assert!(!lost(None, &services));
        assert!(!lost(Some("apps/api"), &services));
        assert!(lost(Some("apps/web"), &services));
        assert!(lost(Some("apps/api"), &[]));
    }
}

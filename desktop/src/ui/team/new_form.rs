//! The form that makes a workspace.
//!
//! ```text
//!  New workspace
//!  Name        [shop                            ]
//!  Your name   [Bat                             ]
//!              @bat is you, @bat-agent is your agent.
//!  Repositories
//!   [x] shop-web    ~/src/shop-web
//!   [x] shop-api    ~/src/shop-api
//!   [ ] cart-demo   in the workspace demo
//!   Choose another folder…
//!  Members' agents work on this computer                              [on]
//!  They read the code of these repositories and change it in folders …
//!  Address     [192.168.1.20 · LAN v]          only while the link is off
//!  Members see your name, your branches there and the names of the files you change.
//!                              Cancel   Make workspace
//! ```
//!
//! Nothing is ticked but the repository the form was opened for: a guess would show the wrong
//! one to others. The computer of who makes a workspace is where the agents of the others work:
//! the switch is on and says what that means. It is not there with an engine that does not know
//! it. Once the workspace is made its chat shows, where the rest is asked.

use gpui::App;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _, v_flex};

use super::data::TeamData;
use super::dialogs::{field, label, plain_refusal, quiet, refused, refused_field};
use super::form_parts::{
    self, Folder, address_field, choose_folder, core_switch, folders, link_first, tick_folders, who_you_are,
};
use super::{calls, core_words};
use crate::api::projects::Project;
use crate::api::team::TeamLink;
use crate::theme;
use crate::ui::overlay::{self, Width};

/// What the members see of who makes or joins a workspace.
pub const MEMBERS_SEE: &str = "Members see your name, your branches there and the names of the files you change.";
/// Why the button is off while no repository is ticked.
pub const TICK_ONE: &str = "Tick at least one repository.";

/// What of the form a refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    Name,
    YourName,
    Repositories,
    Whole,
}

fn about(refusal: &str) -> About {
    match refused_field(refusal) {
        Some("name") => About::Name,
        Some("your_name") => About::YourName,
        Some("project_ids" | "project_id") => About::Repositories,
        _ if refusal.contains("repository") => About::Repositories,
        _ => About::Whole,
    }
}

const NAMES: [(&str, &str); 4] = [
    ("name", "The name"),
    ("your_name", "Your name"),
    ("project_ids", "A repository"),
    ("project_id", "A repository"),
];

/// Why the workspace cannot be made as the form stands, when it cannot. An empty text: a field
/// is empty, which one sees.
fn not_yet(name: &str, your_name: &str, ticked: usize, link_off: bool, address: Option<&str>) -> Option<&'static str> {
    match () {
        _ if name.trim().is_empty() || your_name.trim().is_empty() => Some(""),
        _ if ticked == 0 => Some(TICK_ONE),
        _ if link_off && address.is_none() => Some(""),
        _ => None,
    }
}

struct NewForm {
    data: Entity<TeamData>,
    name: Entity<InputState>,
    your_name: Entity<InputState>,
    /// The projects whose repositories the workspace begins with.
    ticked: Vec<SharedString>,
    /// Those of the project the form was opened from: they stand first in the list.
    of_project: Vec<SharedString>,
    /// Agents of members may work on this computer.
    open: bool,
    /// Where the link listens once it is turned on.
    address: Option<String>,
    sent: bool,
    refusal: Option<(About, SharedString)>,
    dialog: Option<DialogId>,
}

/// Opens the form, with the repositories of `project` ticked that can be chosen.
pub fn open(data: &Entity<TeamData>, project: Option<SharedString>, window: &mut Window, cx: &mut App) {
    let link = data.read(cx).link.clone().unwrap_or_default();
    let state = data.read(cx).app_state().clone();
    let choices = folders(&state.read(cx).projects_sorted(), data.read(cx).rows());
    let (ticked, called) = {
        let state = state.read(cx);
        let project = project.as_deref().and_then(|id| state.project(id));
        ticked_for(project, &choices)
    };
    let me = first_name(&link);
    let data = data.clone();
    let form = cx.new(|cx| {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The name your teammates see")
                .default_value(called)
        });
        let your_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("What the members see for you")
                .default_value(me)
        });
        for input in [&name, &your_name] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(
                input,
                window,
                |this: &mut NewForm, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.make(window, cx);
                    }
                },
            )
            .detach();
        }
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        NewForm {
            data,
            name,
            your_name,
            of_project: ticked.clone(),
            ticked,
            open: true,
            address: form_parts::first_address(&link),
            sent: false,
            refusal: None,
            dialog: None,
        }
    });
    let dialog = overlay::open("New workspace", Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |input, cx| input.focus(window, cx));
    });
}

/// The repositories of a project that can be chosen, and the name its workspace begins with.
fn ticked_for(project: Option<&Project>, choices: &[Folder]) -> (Vec<SharedString>, String) {
    let Some(project) = project else {
        return Default::default();
    };
    let of_it = |folder: &&Folder| {
        let id = folder.project.as_ref();
        !folder.off && (id == project.id || project.holds.iter().any(|held| held == id))
    };
    let ticked: Vec<_> = choices
        .iter()
        .filter(of_it)
        .map(|folder| folder.project.clone())
        .collect();
    let called = if ticked.is_empty() {
        String::new()
    } else {
        project.name.clone()
    };
    (ticked, called)
}

/// The repositories to choose from, those of one project before the others. The order does not
/// change while they are ticked.
fn these_first(mut folders: Vec<Folder>, of_project: &[SharedString]) -> Vec<Folder> {
    folders.sort_by_key(|folder| !of_project.contains(&folder.project));
    folders
}

/// The name a form suggests for this person: the one the system has for them, else that of the
/// computer.
pub(super) fn first_name(link: &TeamLink) -> String {
    let suggested = link
        .suggested_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    suggested.unwrap_or(link.device_name.trim()).to_string()
}

impl NewForm {
    fn folders(&self, cx: &App) -> Vec<Folder> {
        let data = self.data.read(cx);
        let folders = folders(&data.app_state().read(cx).projects_sorted(), data.rows());
        these_first(folders, &self.of_project)
    }

    fn typed(&self, cx: &App) -> (String, String) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        (text(&self.name), text(&self.your_name))
    }

    /// The form asks whether agents of members may work here: the engine knows it.
    fn asks_for_guests(&self, cx: &App) -> bool {
        self.data.read(cx).link.as_ref().is_some_and(|link| link.knows_guests())
    }

    /// The address the link is turned on at: nothing while it is on.
    fn turns_on(&self, cx: &App) -> bool {
        self.data.read(cx).link.as_ref().is_some_and(|link| !link.on)
    }

    fn tick(&mut self, folder: &Folder, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ticked.retain(|id| *id != folder.project);
        if on {
            self.ticked.push(folder.project.clone());
            // A workspace without a name is called like its first repository.
            if self.name.read(cx).value().trim().is_empty() {
                let name = folder.name.clone();
                self.name.update(cx, |input, cx| input.set_value(name, window, cx));
            }
        }
        self.refusal = None;
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.data.read(cx).app_state().clone();
        choose_folder(&state, window, cx, |this: &mut Self, chosen, window, cx| {
            let chosen = chosen.map(|project| folders(&[&project], this.data.read(cx).rows()).remove(0));
            match chosen {
                Ok(folder) if folder.off => {
                    let why = format!("{}: {}.", folder.name, folder.line);
                    this.refusal = Some((About::Repositories, why.into()));
                }
                Ok(folder) => this.tick(&folder, true, window, cx),
                Err(why) => this.refusal = Some((About::Repositories, plain_refusal(&why, &NAMES).into())),
            }
            cx.notify();
        });
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, me) = self.typed(cx);
        let off = self.turns_on(cx);
        if self.sent || not_yet(&name, &me, self.ticked.len(), off, self.address.as_deref()).is_some() {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let projects: Vec<String> = self.ticked.iter().map(SharedString::to_string).collect();
        let address = self.address.clone().filter(|_| off);
        let open = self.asks_for_guests(cx).then_some(self.open);
        let data = self.data.clone();
        let state = data.read(cx).app_state().clone();
        form_parts::send(
            &state,
            window,
            cx,
            move |client| {
                link_first(client, address.as_deref())?;
                calls::new_workspace(client, &name, &me, &projects, open)
            },
            move |workspace, cx| {
                let id = workspace.id.clone();
                data.update(cx, |data, cx| data.took_workspace(workspace, cx));
                let state = data.read(cx).app_state().clone();
                if !id.is_empty() {
                    state.update(cx, |state, cx| state.made_workspace(id, cx));
                }
            },
            |this: &mut Self, refused, window, cx| {
                // The link may be on by now, whatever became of the workspace.
                this.data.update(cx, |data, cx| data.refresh(cx));
                match refused {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let said = plain_refusal(&why, &NAMES);
                        (this.sent, this.refusal) = (false, Some((about(&why), said.into())));
                    }
                }
            },
        );
    }

    fn refusal(&self, at: About) -> Option<SharedString> {
        let found = self.refusal.as_ref().filter(|(about, _)| *about == at);
        found.map(|(_, why)| why.clone())
    }
}

impl Render for NewForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (name, me) = self.typed(cx);
        let off = self.turns_on(cx);
        let link = self.data.read(cx).link.clone().unwrap_or_default();
        let not_yet = not_yet(&name, &me, self.ticked.len(), off, self.address.as_deref());
        let choices = self.folders(cx);
        let view = cx.entity().downgrade();
        let ticks = {
            let (view, known) = (view.clone(), choices.clone());
            // The window comes with the next frame: a tick may write the name.
            let handle = window.window_handle();
            tick_folders(
                "team-new-repo",
                &choices,
                &self.ticked,
                self.sent,
                &p,
                move |id, on, cx| {
                    let Some(folder) = known.iter().find(|folder| folder.project == id).cloned() else {
                        return;
                    };
                    let view = view.clone();
                    cx.defer(move |cx| {
                        handle
                            .update(cx, |_, window, cx| {
                                view.update(cx, |this, cx| this.tick(&folder, on, window, cx)).ok();
                            })
                            .ok();
                    });
                },
            )
        };
        let nothing = choices
            .is_empty()
            .then(|| quiet("Argus knows no repository on this computer yet. Choose its folder.", &p));
        let repositories = v_flex()
            .w_full()
            .gap(theme::XS)
            .child(label("Repositories", &p))
            .when(!choices.is_empty(), |s| s.child(ticks))
            .children(nothing)
            .child(
                div().child(
                    overlay::button("team-new-folder", "Choose another folder…")
                        .ghost()
                        .disabled(self.sent)
                        .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                ),
            )
            .children(self.refusal(About::Repositories).map(|why| refused(why, &p)));
        let guests = self.asks_for_guests(cx).then(|| {
            core_switch(
                "team-new-core",
                self.open,
                (core_words::SWITCH, core_words::MEANS),
                self.sent,
                &p,
                cx.listener(|this, on: &bool, _, cx| {
                    this.open = *on;
                    cx.notify();
                }),
            )
        });
        let address = off.then(|| {
            address_field(
                "team-new-address",
                &link,
                self.address.as_deref(),
                self.sent,
                &p,
                move |ip, cx| {
                    view.update(cx, |this, cx| {
                        this.address = Some(ip);
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        let you = who_you_are(&me);
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Name", Input::new(&self.name), self.refusal(About::Name), &p))
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(field(
                        "Your name",
                        Input::new(&self.your_name),
                        self.refusal(About::YourName),
                        &p,
                    ))
                    .children(you.map(|you| quiet(you, &p))),
            )
            .child(repositories)
            .children(guests)
            .children(address)
            .child(quiet(MEMBERS_SEE, &p))
            .children(self.refusal(About::Whole).map(|why| refused(why, &p)));
        let hint = not_yet.filter(|why| !why.is_empty() && !self.sent);
        let foot = overlay::foot()
            .children(hint.map(|why| div().flex_1().child(quiet(why, &p))))
            .child(overlay::cancel("team-new-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("team-new-make", "Make workspace")
                    .primary()
                    .loading(self.sent)
                    .disabled(not_yet.is_some() || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_needs_two_names_a_repository_and_an_address_while_the_link_is_off() {
        assert_eq!(not_yet("shop", "Bat", 1, false, None), None);
        assert_eq!(not_yet("shop", "Bat", 1, true, Some("192.168.1.20")), None);
        assert_eq!(not_yet(" ", "Bat", 1, false, None), Some(""));
        assert_eq!(not_yet("shop", " ", 1, false, None), Some(""));
        assert_eq!(not_yet("shop", "Bat", 0, false, None), Some(TICK_ONE));
        // The link is off and this computer has no address: the field says so.
        assert_eq!(not_yet("shop", "Bat", 1, true, None), Some(""));
    }

    #[test]
    fn a_refusal_stands_under_what_it_is_about() {
        assert_eq!(about("`name` is empty"), About::Name);
        assert_eq!(about("`your_name` is empty"), About::YourName);
        assert_eq!(
            about("`project_ids`: this project has a workspace already"),
            About::Repositories
        );
        assert_eq!(
            about("The repository cart-demo is in the workspace demo already."),
            About::Repositories
        );
        assert_eq!(about("the team link is off"), About::Whole);
        assert_eq!(plain_refusal("`your_name` is empty", &NAMES), "Your name is empty");
    }

    #[test]
    fn the_name_of_the_person_is_suggested_and_else_that_of_the_computer() {
        let link = |suggested: Option<&str>| TeamLink {
            suggested_name: suggested.map(str::to_string),
            device_name: "Mac of Bat".into(),
            ..Default::default()
        };
        assert_eq!(first_name(&link(Some("Bat"))), "Bat");
        assert_eq!(first_name(&link(Some(" "))), "Mac of Bat");
        assert_eq!(first_name(&link(None)), "Mac of Bat");
    }

    #[test]
    fn a_workspace_made_from_a_project_begins_with_its_repositories() {
        let all = crate::scope::tests::projects();
        let projects: Vec<&Project> = all.iter().filter(|one| !one.missing).collect();
        let choices = folders(&projects, &[]);
        let work = projects.iter().copied().find(|one| one.id == "work");
        let (ticked, called) = ticked_for(work, &choices);
        assert_eq!((ticked.len(), called.as_str()), (2, "Work"));
        let listed = these_first(choices.clone(), &ticked);
        let first: Vec<&str> = listed.iter().take(2).map(|folder| folder.project.as_ref()).collect();
        assert_eq!(first, ["api", "web"]);
        assert_eq!(listed.len(), choices.len());
        // From nowhere: nothing is ticked, and the list stays as it is.
        assert_eq!(ticked_for(None, &choices), (Vec::new(), String::new()));
        assert_eq!(these_first(choices.clone(), &[]), choices);
    }
}

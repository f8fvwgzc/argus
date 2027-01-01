//! The form that adds repositories of this computer to a workspace.
//!
//! ```text
//!  Add repositories
//!   [x] shop-deploy  ~/src/shop-deploy
//!   [ ] cart-demo    in the workspace demo
//!   Choose another folder…
//!  Members' agents work on this computer                              [on]
//!  They read the code of these repositories and change it in folders …
//!  Every member can connect a folder of their own. …
//!                                          Cancel   Add
//! ```
//!
//! The switch is one for the whole workspace: it is on at first, or as it was decided there
//! already. With an engine that does not know it the last line is all.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    div,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::dialog::DialogId;
use gpui_component::{Disableable as _, WindowExt as _, v_flex};

use super::data::TeamData;
use super::dialogs::{plain_refusal, quiet, refused};
use super::form_parts::{Folder, choose_folder, core_switch, folders, tick_folders};
use super::{calls, core_words};
use crate::api::team::Workspace;
use crate::theme;
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::Tone;

/// What adding one means for the others. `shown`: this person shows them the open changes
/// ([`page::SHOW_OPEN`](super::page::SHOW_OPEN)); `guests`: agents of members can work here, and
/// the switch over it says what they read.
fn every_member(shown: bool, guests: bool) -> &'static str {
    match (shown, guests) {
        (true, false) => "Every member connects their own folder. The members see the lines you change in yours.",
        (false, false) => "Every member connects their own folder. No code is sent.",
        (true, true) => {
            "A member who has the code can connect a folder of their own. The members see the lines you change in yours."
        }
        (false, true) => {
            "A member who has the code can connect a folder of their own. No copy of the repository is sent."
        }
    }
}

const NAMES: [(&str, &str); 2] = [("project_id", "The repository"), ("name", "The name")];

struct AddForm {
    data: Entity<TeamData>,
    workspace: String,
    ticked: Vec<SharedString>,
    /// Agents of members may work on this computer.
    open: bool,
    sent: bool,
    /// Why a repository was not added, each with its name; the others were.
    refusals: Vec<SharedString>,
    dialog: Option<DialogId>,
}

/// The repositories of this computer that were not added, each with its reason, and the
/// workspace after the last one that was.
#[derive(Default)]
struct Added {
    workspace: Option<Workspace>,
    refused: Vec<(SharedString, String)>,
}

/// Opens the form.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let state = data.read(cx).app_state().clone();
    // What was decided for the workspace stands: adding a repository opens nothing by itself.
    let decided = data
        .read(cx)
        .workspace(workspace)
        .and_then(|held| held.core.as_ref()?.open);
    let open = decided.unwrap_or(true);
    let (data, workspace) = (data.clone(), workspace.to_string());
    let form = cx.new(|cx| {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        AddForm {
            data,
            workspace,
            ticked: Vec::new(),
            open,
            sent: false,
            refusals: Vec::new(),
            dialog: None,
        }
    });
    let dialog = overlay::open("Add repositories", Width::Form, &form, window, cx);
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

/// A refusal under the list: which repository, and why.
fn refusal(name: &str, why: &str) -> SharedString {
    format!("{name}: {}", plain_refusal(why, &NAMES)).into()
}

impl AddForm {
    /// The form asks whether agents of members may work here: the engine knows it.
    fn asks_for_guests(&self, cx: &App) -> bool {
        self.data.read(cx).link.as_ref().is_some_and(|link| link.knows_guests())
    }

    fn folders(&self, cx: &App) -> Vec<Folder> {
        let data = self.data.read(cx);
        folders(&data.app_state().read(cx).projects_sorted(), data.rows())
    }

    fn tick(&mut self, project: SharedString, on: bool, cx: &mut Context<Self>) {
        self.ticked.retain(|id| *id != project);
        if on {
            self.ticked.push(project);
        }
        self.refusals.clear();
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.data.read(cx).app_state().clone();
        choose_folder(&state, window, cx, |this: &mut Self, chosen, _, cx| {
            let chosen = chosen.map(|project| folders(&[&project], this.data.read(cx).rows()).remove(0));
            match chosen {
                Ok(folder) if folder.off => {
                    this.refusals = vec![format!("{}: {}.", folder.name, folder.line).into()];
                }
                Ok(folder) => this.tick(folder.project, true, cx),
                Err(why) => this.refusals = vec![plain_refusal(&why, &NAMES).into()],
            }
            cx.notify();
        });
    }

    /// Adds what is ticked, one after the other: what the engine refuses stays ticked.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sent || self.ticked.is_empty() {
            return;
        }
        self.sent = true;
        self.refusals.clear();
        cx.notify();
        let (id, projects) = (self.workspace.clone(), self.ticked.clone());
        let open = self.asks_for_guests(cx).then_some(self.open);
        let data = self.data.clone();
        let state = data.read(cx).app_state().clone();
        let names: Vec<(SharedString, String)> = self
            .folders(cx)
            .into_iter()
            .map(|folder| (folder.project, folder.name))
            .collect();
        let task = state.read(cx).call(cx, move |client| {
            let mut added = Added::default();
            for project in projects {
                match calls::add_repo(client, &id, &project, None, open) {
                    Ok(workspace) => added.workspace = Some(workspace),
                    Err(error) => added.refused.push((project, error.to_string())),
                }
            }
            Ok(added)
        });
        cx.spawn_in(window, async move |this, cx| {
            let added = task.await.unwrap_or_default();
            data.update(cx, |data, cx| {
                match added.workspace {
                    Some(workspace) => data.took_workspace(workspace, cx),
                    None => data.refresh(cx),
                }
                // The rows say which repository is in which workspace.
                data.refresh(cx);
            });
            let named = |project: &SharedString| {
                let found = names.iter().find(|(id, _)| id == project);
                found.map_or("A repository", |(_, name)| name.as_str()).to_string()
            };
            let said: Vec<SharedString> = added
                .refused
                .iter()
                .map(|(project, why)| refusal(&named(project), why))
                .collect();
            let shown = this.update_in(cx, |this, window, cx| {
                this.sent = false;
                this.ticked = added.refused.iter().map(|(project, _)| project.clone()).collect();
                this.refusals = said.clone();
                if let Some(dialog) = this.dialog.filter(|_| said.is_empty()) {
                    window.close_dialog_by_id(dialog, cx);
                }
                cx.notify();
                window.has_active_dialog(cx)
            });
            // The form is closed: what was refused is said on the card under the page.
            if let (Some(why), Err(_) | Ok(false)) = (said.first(), shown) {
                state.update(cx, |state, cx| state.say(why.clone(), Tone::Bad, cx));
            }
        })
        .detach();
    }
}

impl Render for AddForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let choices = self.folders(cx);
        let held = self.data.read(cx).workspace(&self.workspace);
        let shown = held.is_some_and(|workspace| workspace.show_open);
        let view = cx.entity().downgrade();
        let ticks = tick_folders(
            "team-add-repo",
            &choices,
            &self.ticked,
            self.sent,
            &p,
            move |project, on, cx| {
                view.update(cx, |this, cx| this.tick(project, on, cx)).ok();
            },
        );
        let nothing = choices
            .is_empty()
            .then(|| quiet("Argus knows no repository on this computer yet. Choose its folder.", &p));
        let asks = self.asks_for_guests(cx);
        let guests = asks.then(|| {
            core_switch(
                "team-add-core",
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
        let body = v_flex()
            .gap(theme::SM)
            .when(!choices.is_empty(), |s| s.child(ticks))
            .children(nothing)
            .child(
                div().child(
                    overlay::button("team-add-folder", "Choose another folder…")
                        .ghost()
                        .disabled(self.sent)
                        .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                ),
            )
            .children(guests)
            .child(quiet(every_member(shown, asks), &p))
            .children(self.refusals.iter().map(|why| refused(why.clone(), &p)));
        let label = match self.ticked.len() {
            0 | 1 => "Add".to_string(),
            n => format!("Add {n}"),
        };
        let foot = overlay::foot()
            .child(overlay::cancel("team-add-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("team-add-add", label)
                    .primary()
                    .loading(self.sent)
                    .disabled(self.ticked.is_empty() || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_which_repository_it_is_about() {
        assert_eq!(
            refusal("notes", "It has no commit yet."),
            "notes: It has no commit yet."
        );
        assert_eq!(
            refusal("web", "`project_id` is not a project"),
            "web: The repository is not a project"
        );
    }

    #[test]
    fn what_adding_means_follows_the_switch_for_open_changes() {
        assert!(every_member(false, false).ends_with("No code is sent."));
        assert!(every_member(true, false).ends_with("The members see the lines you change in yours."));
        // What an agent reads here goes to its member: that no code is sent would not be true.
        assert!(!every_member(false, true).contains("No code"));
        assert!(every_member(true, true).ends_with("the lines you change in yours."));
    }
}

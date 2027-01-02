//! What the forms of a workspace share: how one sends and closes, the name behind `@`, the
//! address the team link listens on, the rows of a choice, the repositories of this computer to
//! tick, and whether agents of members may work on this computer.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::dialogs::{label, quiet};
use super::{calls, link_page};
use crate::api::projects::Project;
use crate::api::team::{LinkPatch, TeamLink, WorkspaceRow};
use crate::api::{ApiError, Client};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::projects::data::make_project;
use crate::ui::projects::style;
use crate::ui::widgets::Tone;

/// Sends what a form is for. `went` runs with the answer also when the dialog was closed
/// meanwhile: what was made is there. `answered` tells the form that it went (`None`) or what
/// the engine refused; a refusal nobody can see in a form any more is said on the card under
/// the page.
pub(super) fn send<F: 'static, T: Send + 'static>(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<F>,
    call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
    went: impl FnOnce(T, &mut App) + 'static,
    answered: impl FnOnce(&mut F, Option<String>, &mut Window, &mut Context<F>) + 'static,
) {
    let task = state.read(cx).call(cx, call);
    let state = state.clone();
    cx.spawn_in(window, async move |this, cx| {
        let refused = match task.await.map_err(|error| error.to_string()) {
            Ok(answer) => {
                cx.update(|_, cx| went(answer, cx)).ok();
                None
            }
            Err(why) => Some(why),
        };
        let told = refused.clone();
        let shown = this.update_in(cx, |this, window, cx| {
            answered(this, told, window, cx);
            cx.notify();
            window.has_active_dialog(cx)
        });
        if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
            state.update(cx, |state, cx| state.say(why, Tone::Bad, cx));
        }
    })
    .detach();
}

// ------------------------------------------------------------------------------------------
// The name behind @
// ------------------------------------------------------------------------------------------

/// A typed name as it is written behind `@`: small letters and digits, and a hyphen for what
/// stands between them. The engine gives the real one (two members with one name get more).
pub fn handle(name: &str) -> String {
    let mut handle = String::new();
    for letter in name.trim().chars().flat_map(char::to_lowercase) {
        match letter.is_alphanumeric() {
            true => handle.push(letter),
            false if !handle.ends_with('-') => handle.push('-'),
            false => {}
        }
    }
    handle.trim_matches('-').to_string()
}

/// The line under the field of the own name: what the others write to reach this person and
/// their agent. Nothing for a name the engine has to change.
pub fn who_you_are(name: &str) -> Option<String> {
    let handle = handle(name);
    let taken = handle.is_empty() || handle == "agents" || handle.ends_with("-agent");
    (!taken).then(|| format!("@{handle} is you, @{handle}-agent is your agent."))
}

// ------------------------------------------------------------------------------------------
// The address of the link
// ------------------------------------------------------------------------------------------

/// What a form says beside the address while the link is off.
pub const TURNS_ON: &str = "This turns the team link on: teammates on this network reach Argus at this address.";

/// The address a form begins with while the link is off: the one it had, else the first one of
/// the local network, else the first there is.
pub fn first_address(link: &TeamLink) -> Option<String> {
    let choices = link_page::choices(link);
    let had = link.address.as_deref().map(str::trim).filter(|ip| !ip.is_empty());
    let lan = || choices.iter().find(|address| address.kind == "lan");
    let first = || lan().or_else(|| choices.first()).map(|address| address.ip.clone());
    had.map(str::to_string).or_else(first)
}

/// Turns the link on at `address` before what needs it; `None`: it is on already.
pub(super) fn link_first(client: &Client, address: Option<&str>) -> Result<(), ApiError> {
    let Some(address) = address else { return Ok(()) };
    let patch = LinkPatch {
        address: Some(address.to_string()),
        ..LinkPatch::switch(true)
    };
    calls::set_link(client, &patch).map(|_| ())
}

/// The field with the address of the link: only while the link is off. Without any address it
/// says so, and the button of the form stays off.
pub(super) fn address_field(
    id: &'static str,
    link: &TeamLink,
    chosen: Option<&str>,
    disabled: bool,
    p: &Palette,
    pick: impl Fn(String, &mut App) + 'static,
) -> AnyElement {
    let choices: Vec<(String, String)> = link_page::choices(link)
        .into_iter()
        .map(|address| (address.ip.clone(), link_page::address_label(address)))
        .collect();
    if choices.is_empty() {
        return v_flex()
            .w_full()
            .gap(theme::XS)
            .child(label("Address", p))
            .child(quiet(link_page::NO_ADDRESSES, p))
            .into_any_element();
    }
    let named = choices.iter().find(|(ip, _)| Some(ip.as_str()) == chosen);
    let text = named.map_or_else(|| "Choose an address".to_string(), |(_, label)| label.clone());
    let (chosen, pick) = (chosen.map(str::to_string), std::rc::Rc::new(pick));
    let select = Button::new(id)
        .label(text)
        .dropdown_caret(true)
        .rounded(theme::RADIUS_BUTTON)
        .disabled(disabled)
        .dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (ip, label)| {
                let (pick, ip, on) = (pick.clone(), ip.clone(), Some(ip) == chosen.as_ref());
                let item = PopupMenuItem::new(label.clone()).checked(on);
                menu.item(item.on_click(move |_, _, cx| pick(ip.clone(), cx)))
            })
        });
    v_flex()
        .w_full()
        .gap(theme::XS)
        .child(label("Address", p))
        .child(h_flex().child(select))
        .child(quiet(TURNS_ON, p))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Rows of a choice
// ------------------------------------------------------------------------------------------

/// A choice of one: a row for each, with its name and a sentence that says what it means.
/// `chosen`: which; nothing is chosen before the person did.
pub(super) fn one_of(
    id: &'static str,
    rows: &[(&'static str, SharedString)],
    chosen: Option<usize>,
    disabled: bool,
    p: &Palette,
) -> RadioGroup {
    let hover = p.hover;
    let rows = rows.iter().enumerate().map(|(at, (name, text))| {
        let on = Some(at) == chosen;
        Radio::new(SharedString::from(format!("{id}-{at}")))
            .accessibility_label(*name)
            .aria_description(text.clone())
            .w_full()
            .min_h(px(36.))
            .px(theme::MD)
            .py(theme::SM)
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .when(on, |s| s.bg(p.list_active))
            .when(!on, |s| s.hover(move |s| s.bg(hover)))
            .child(div().text_size(theme::MESSAGE).child(*name))
            .child(
                div()
                    // The words are as wide as the row, and stand behind its circle: without room
                    // at the right they would run out of it by as much.
                    .pr(px(24.))
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(text.clone()),
            )
    });
    RadioGroup::vertical(id)
        .flex_none()
        .gap(px(2.))
        .selected_index(chosen)
        .disabled(disabled)
        .children(rows)
}

/// A repository of this computer that a form can begin with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub project: SharedString,
    pub name: String,
    /// Its folder, or why it cannot be chosen.
    pub line: String,
    pub off: bool,
}

/// The repositories of this computer, those that can be chosen first. A repository is in one
/// workspace only, and a folder without git has no branches to share. A folder whose repositories
/// are listed is left out.
pub fn folders(projects: &[&Project], rows: &[WorkspaceRow]) -> Vec<Folder> {
    let stands_for_others = |project: &Project| {
        let mut others = projects.iter().filter(|one| one.id != project.id);
        !project.is_repository() && others.any(|one| one.is_repository() && project.holds.contains(&one.id))
    };
    let mut folders: Vec<Folder> = projects
        .iter()
        .filter(|project| !stands_for_others(project))
        .map(|project| {
            let taken = rows
                .iter()
                .find(|row| row.project_id == project.id || row.repo_of(&project.id).is_some());
            let why = match taken {
                Some(row) => Some(format!("in the workspace {}", row.name)),
                None if project.key_kind == "folder" => Some("not a git repository".to_string()),
                None if project.missing => Some("its folder is not there".to_string()),
                None => None,
            };
            Folder {
                project: project.id.clone().into(),
                name: project.name.clone(),
                off: why.is_some(),
                line: why.unwrap_or_else(|| style::tilde(&project.root)),
            }
        })
        .collect();
    folders.sort_by_key(|folder| folder.off);
    folders
}

/// Repositories to tick, in a list that scrolls when there are many.
pub(super) fn tick_folders(
    id: &'static str,
    folders: &[Folder],
    ticked: &[SharedString],
    disabled: bool,
    p: &Palette,
    tick: impl Fn(SharedString, bool, &mut App) + Clone + 'static,
) -> AnyElement {
    let rows = folders.iter().map(|folder| {
        let (tick, project) = (tick.clone(), folder.project.clone());
        let names = h_flex()
            .w_full()
            .min_w_0()
            .gap(theme::SM)
            .child(div().flex_none().child(folder.name.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(folder.line.clone()),
            );
        Checkbox::new(SharedString::from(format!("{id}-{}", folder.project)))
            .accessibility_label(folder.name.clone())
            .checked(ticked.contains(&folder.project))
            .disabled(folder.off || disabled)
            .small()
            .w_full()
            .py(px(5.))
            .child(names)
            .on_click(move |on: &bool, _, cx| tick(project.clone(), *on, cx))
    });
    div()
        .id(id)
        .w_full()
        .max_h(px(176.))
        .overflow_y_scroll()
        .child(v_flex().w_full().children(rows))
        .into_any_element()
}

/// What agents of members may do on this computer (`label`), with what that means (`means`): the
/// person reads it before the click that sends it.
pub(super) fn core_switch(
    id: impl Into<gpui::ElementId>,
    on: bool,
    (label, means): (&'static str, &'static str),
    disabled: bool,
    p: &Palette,
    click: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let words = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(div().text_size(theme::MESSAGE).text_color(p.ink).child(label))
        .child(quiet(means, p));
    let switch = Switch::new(id)
        .checked(on)
        .disabled(disabled)
        .accessibility_label(label)
        .on_click(click);
    h_flex()
        .w_full()
        .items_start()
        .gap(theme::LG)
        .child(words)
        .child(div().flex_none().child(switch))
        .into_any_element()
}

/// Asks for a folder and gives the project of it: the one Argus has, or a new one. Nothing
/// happens when the choice is cancelled.
pub(super) fn choose_folder<V: 'static>(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<Project, String>, &mut Window, &mut Context<V>) + 'static,
) {
    let asked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    let state = state.clone();
    cx.spawn_in(window, async move |this, cx| {
        let folder = match asked.await {
            Ok(Ok(Some(folders))) => folders.into_iter().next(),
            Ok(Err(error)) => {
                let why = error.to_string();
                this.update_in(cx, |this, window, cx| then(this, Err(why), window, cx))
                    .ok();
                return;
            }
            Ok(Ok(None)) | Err(_) => None,
        };
        let Some(folder) = folder.map(|folder| folder.to_string_lossy().to_string()) else {
            return;
        };
        let Ok(task) = state.update(cx, |state, cx| {
            Ok::<_, ()>(state.call(cx, move |client| make_project(client, &folder, None)))
        }) else {
            return;
        };
        let made = task.await.map_err(|error| error.to_string());
        if made.is_ok() {
            state.update(cx, |state, cx| state.refresh(cx));
        }
        this.update_in(cx, |this, window, cx| then(this, made, window, cx)).ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::Address;
    use crate::api::workspace::RepoRow;

    #[test]
    fn a_name_is_written_behind_at_in_small_letters_without_spaces() {
        assert_eq!(handle("Bat"), "bat");
        assert_eq!(handle("  Tomo  Ito "), "tomo-ito");
        assert_eq!(handle("田中"), "田中");
        assert_eq!(handle("Mac of Saraa (2)"), "mac-of-saraa-2");
        assert_eq!(handle(" - "), "");
        assert_eq!(
            who_you_are("Bat").as_deref(),
            Some("@bat is you, @bat-agent is your agent.")
        );
        // Names the engine gives another handle: nothing false is said.
        for name in ["", "Agents", "My agent"] {
            assert_eq!(who_you_are(name), None, "{name}");
        }
    }

    #[test]
    fn the_first_address_is_the_one_it_had_and_then_one_of_the_local_network() {
        let address = |ip: &str, kind: &str| Address {
            ip: ip.into(),
            kind: kind.into(),
            ..Default::default()
        };
        let link = TeamLink {
            addresses: vec![address("100.64.0.7", "vpn"), address("192.168.1.24", "lan")],
            ..Default::default()
        };
        assert_eq!(first_address(&link).as_deref(), Some("192.168.1.24"));
        let vpn = TeamLink {
            addresses: vec![address("100.64.0.7", "vpn")],
            ..Default::default()
        };
        assert_eq!(first_address(&vpn).as_deref(), Some("100.64.0.7"));
        let had = TeamLink {
            address: Some("100.64.0.7".into()),
            ..link
        };
        assert_eq!(first_address(&had).as_deref(), Some("100.64.0.7"));
        assert_eq!(first_address(&TeamLink::default()), None);
    }

    #[test]
    fn a_repository_that_cannot_be_chosen_says_why_and_stands_last() {
        let project = |id: &str, name: &str, kind: &str| Project {
            id: id.into(),
            name: name.into(),
            root: format!("/srv/{name}"),
            key_kind: kind.into(),
            ..Default::default()
        };
        let (cart, notes) = (project("1", "cart", "git"), project("2", "notes", "folder"));
        let (web, gone) = (
            project("3", "web", "git"),
            Project {
                missing: true,
                ..project("4", "gone", "git")
            },
        );
        let rows = [WorkspaceRow {
            name: "demo".into(),
            repos: vec![RepoRow {
                project_id: Some("1".into()),
                ..Default::default()
            }],
            ..Default::default()
        }];
        let found = folders(&[&cart, &notes, &web, &gone], &rows);
        let said: Vec<(&str, &str, bool)> = found
            .iter()
            .map(|f| (f.name.as_str(), f.line.as_str(), f.off))
            .collect();
        assert_eq!(
            said,
            [
                ("web", "/srv/web", false),
                ("cart", "in the workspace demo", true),
                ("notes", "not a git repository", true),
                ("gone", "its folder is not there", true),
            ]
        );
    }

    #[test]
    fn a_folder_is_left_out_where_its_repositories_are_listed() {
        let all = crate::scope::tests::projects();
        let listed = |ids: &[&str]| -> Vec<String> {
            let projects: Vec<&Project> = all.iter().filter(|one| ids.contains(&one.id.as_str())).collect();
            let folders = folders(&projects, &[]);
            folders.iter().map(|folder| folder.project.to_string()).collect()
        };
        assert_eq!(listed(&["work", "api", "web"]), ["api", "web"]);
        // Alone it says why it cannot be chosen.
        assert_eq!(listed(&["work"]), ["work"]);
    }
}

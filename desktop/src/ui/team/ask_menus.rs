//! The two menus of the message box: whose agent to ask, and which branch it is about. They
//! only write names into the text, so that it always says by itself who starts; what a name
//! means is in the line over the buttons (`message_line.rs`).

use std::sync::Arc;

use gpui::{AnyElement, App, Entity, IntoElement, SharedString, Styled as _, Window, px};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::TextareaState;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::agent_words::{agent_of, is_away, is_earlier, may};
use super::data::TeamData;
use super::dialogs::{self, Ask};
use super::names;
use crate::api::team::{Member, Workspace};
use crate::theme::{self, Palette};
use crate::ui::{composer, icons, parts};

/// A text with `name` (`@saraa-agent`, `#fix-login`) in front, behind the names that stand there
/// already. A name that is in the text goes out of it.
pub fn toggled(text: &str, name: &str) -> String {
    let text = text.trim_start();
    let ends = |behind: &str| {
        behind
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '-' && c != '_')
    };
    if let Some((at, _)) = text.match_indices(name).find(|(at, _)| ends(&text[at + name.len()..])) {
        let (before, behind) = (&text[..at], &text[at + name.len()..]);
        return format!("{before}{}", behind.strip_prefix(' ').unwrap_or(behind));
    }
    let names = text
        .split_inclusive(char::is_whitespace)
        .take_while(|word| word.starts_with(['@', '#']));
    let (front, rest) = text.split_at(names.map(str::len).sum());
    let gap = if front.is_empty() || front.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    format!("{front}{gap}{name} {rest}")
}

/// Puts a name into the box, or takes it out, and lets the person go on writing.
fn write(message: &Entity<TextareaState>, name: &str, window: &mut Window, cx: &mut App) {
    let text = toggled(&message.read(cx).value(), name);
    composer::put(message, text, window, cx);
    message.update(cx, |input, cx| input.focus(window, cx));
}

/// The small words under the name of an agent, and whether it can be asked.
fn under(member: &Member) -> (String, bool) {
    if is_earlier(member) {
        return ("Argus 0.8.0: can be asked after an update".into(), false);
    }
    let Some(told) = member.agent.as_ref().filter(|agent| agent.is_on()) else {
        return ("off".into(), member.me);
    };
    match is_away(member) {
        true => (format!("{} · the computer is away", may(&told.level)), true),
        false => (may(&told.level).into(), true),
    }
}

fn button(id: &'static str, label: &'static str, icon: gpui_component::Icon) -> Button {
    Button::new(id)
        .label(label)
        .icon(icon.size(px(12.)))
        .dropdown_caret(true)
        .ghost()
        .small()
        .rounded(theme::RADIUS_BUTTON)
}

/// "Ask an agent".
pub fn agents(
    data: &Entity<TeamData>,
    message: &Entity<TextareaState>,
    workspace: &Arc<Workspace>,
    p: &Palette,
) -> AnyElement {
    let (data, message, workspace, p) = (data.clone(), message.clone(), workspace.clone(), *p);
    button("team-ask-agent", "Ask an agent", icons::dense::bot())
        .dropdown_menu_with_anchor(gpui::Anchor::BottomLeft, move |menu, _, cx| {
            let named = names::read(&message.read(cx).value(), &workspace);
            let here = workspace.members.iter().filter(|member| !member.left);
            // The own one first: it is the nearest.
            let (own, others): (Vec<&Member>, Vec<&Member>) = here.partition(|member| member.me);
            let mut menu = menu.scrollable(true).max_h(px(360.));
            for member in own.into_iter().chain(others) {
                let (line, may_ask) = under(member);
                if is_earlier(member) {
                    let item = parts::menu_item(agent_of(member), &[SharedString::from(line)], &p);
                    menu = menu.item(item.disabled(true));
                    continue;
                }
                let handle = member.agent.as_ref().map(|agent| format!("@{}", agent.handle));
                let Some(handle) = handle.filter(|handle| handle.len() > 1) else {
                    continue;
                };
                let is_off = !member.agent.as_ref().is_some_and(|agent| agent.is_on());
                let item = parts::menu_item(agent_of(member), &[SharedString::from(line)], &p)
                    .checked(named.agents.contains(&member.id))
                    .disabled(!may_ask);
                let (data, message, id) = (data.clone(), message.clone(), workspace.id.clone());
                menu = menu.item(item.on_click(move |_, window, cx| match is_off {
                    // The own one is off: the way to turn it on.
                    true => dialogs::open(Ask::MyAgent { workspace: id.clone() }, &data, window, cx),
                    false => write(&message, &handle, window, cx),
                }));
            }
            let on = workspace
                .members
                .iter()
                .filter(|member| !member.left && member.agent.as_ref().is_some_and(|agent| agent.is_on()));
            match on.count() {
                0 | 1 => menu,
                on => {
                    let message = message.clone();
                    let all = PopupMenuItem::new(format!("All agents ({on})")).checked(named.all);
                    menu.separator().item(all.on_click(move |_, window, cx| {
                        write(&message, &format!("@{}", names::ALL), window, cx);
                    }))
                }
            }
        })
        .into_any_element()
}

/// "Branch".
pub fn branches(
    data: &Entity<TeamData>,
    message: &Entity<TextareaState>,
    workspace: &Arc<Workspace>,
    p: &Palette,
) -> AnyElement {
    let (data, message, workspace, p) = (data.clone(), message.clone(), workspace.clone(), *p);
    button("team-ask-branch", "Branch", icons::dense::git_branch())
        .dropdown_menu_with_anchor(gpui::Anchor::BottomLeft, move |menu, _, cx| {
            let named = names::read(&message.read(cx).value(), &workspace);
            let mut menu = menu.scrollable(true).max_h(px(360.));
            for branch in workspace.open_branches() {
                let repos: Vec<String> = branch.repos.iter().map(|repo| repo.repo.clone()).collect();
                let line = workspace.repo_names(&repos).join(", ");
                let name = format!("#{}", branch.name);
                let item = parts::menu_item(name.clone(), &[SharedString::from(line)], &p)
                    .checked(named.branches.contains(&branch.id));
                let message = message.clone();
                menu = menu.item(item.on_click(move |_, window, cx| write(&message, &name, window, cx)));
            }
            if workspace.open_branches().next().is_some() {
                menu = menu.separator();
            }
            let (data, id) = (data.clone(), workspace.id.clone());
            menu.item(PopupMenuItem::new("New branch…").on_click(move |_, window, cx| {
                let ask = Ask::NewBranch {
                    workspace: id.clone(),
                    name: None,
                };
                dialogs::open(ask, &data, window, cx);
            }))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_goes_in_front_behind_the_others_and_out_again() {
        assert_eq!(toggled("", "@saraa-agent"), "@saraa-agent ");
        assert_eq!(toggled("where is it?", "@saraa-agent"), "@saraa-agent where is it?");
        assert_eq!(
            toggled("@saraa-agent where is it?", "#fix-login"),
            "@saraa-agent #fix-login where is it?"
        );
        assert_eq!(toggled("@saraa-agent", "@tomo-agent"), "@saraa-agent @tomo-agent ");
        // A second click takes it out, also from the middle of a sentence.
        assert_eq!(toggled("@saraa-agent where is it?", "@saraa-agent"), "where is it?");
        assert_eq!(toggled("ask @saraa-agent now", "@saraa-agent"), "ask now");
        // A longer name that begins alike is another one.
        assert_eq!(
            toggled("#fix-login-2 look", "#fix-login"),
            "#fix-login-2 #fix-login look"
        );
    }

    #[test]
    fn an_agent_that_is_off_cannot_be_asked_but_the_own_one_can_be_turned_on() {
        let off = |me: bool| Member {
            me,
            ..Default::default()
        };
        assert_eq!(under(&off(false)), ("off".into(), false));
        assert_eq!(under(&off(true)), ("off".into(), true));
        // With 0.8.0 there is nothing to switch on: it is not called off.
        let earlier = Member {
            version: 1,
            ..Default::default()
        };
        let (line, may_ask) = under(&earlier);
        assert!(line.starts_with("Argus 0.8.0") && !may_ask);
    }
}
